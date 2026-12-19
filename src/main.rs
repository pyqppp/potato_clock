mod ai;
mod app;
mod record;
mod term;
mod ui;
mod wave;

use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};

fn main() {
    if let Err(err) = run() {
        eprintln!("错误：{err}");
        std::process::exit(1);
    }
}

fn run() -> io::Result<()> {
    let _guard = term::TerminalGuard::enter()?;
    let mut renderer = ui::Renderer::new();
    let mut form = ui::Form::new();

    loop {
        let (width, height) = ui::terminal_size();
        let lines = ui::center_vertically(ui::form_lines(&form, width), height);
        renderer.draw(&lines, width, height)?;
        if event::poll(Duration::from_millis(80))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    match ui::handle_form_key(&mut form, key) {
                        ui::FormAction::Start => break,
                        ui::FormAction::Quit => return Ok(()),
                        ui::FormAction::Continue => {}
                    }
                }
                _ => {}
            }
        }
    }

    let sink = record::FileSink::new(record::data_dir().join("sessions.jsonl"))?;
    let settings = app::Settings::from_minutes(form.focus_min, form.break_min);
    let summarizer = ai::Summarizer::from_default_config();
    let mut application = app::App::new(settings, Box::new(sink), Instant::now());
    if let Some(err) = summarizer.load_error() {
        application.warn = Some(format!("AI 未启用：{err}"));
    }
    term::phase_sound(record::PhaseKind::Focus);

    let mut last_lines: Vec<String> = Vec::new();
    while !application.quit {
        while let Some(outcome) = summarizer.try_recv() {
            application.apply_note_outcome(outcome);
        }

        let now = Instant::now();
        application.tick(now);
        let (width, height) = ui::terminal_size();
        let max_scroll = ui::max_note_scroll(&application, width, height);
        application.note_scroll = application.note_scroll.min(max_scroll);

        if let Some(next_kind) = application.take_phase_transition() {
            let banner = application
                .banner_text(now)
                .unwrap_or("阶段切换")
                .to_string();
            term::phase_sound(next_kind);
            term::notify("番茄钟", &banner);

            let reveal_lines = ui::dashboard_lines(&application, now, width, height);
            wave::play(width, height, &last_lines, &reveal_lines)?;
            let after = Instant::now();
            application.hold_banner(after);
            let after_lines = ui::dashboard_lines(&application, after, width, height);
            renderer.reset();
            renderer.draw(&after_lines, width, height)?;
            last_lines = after_lines;
        } else {
            let lines = ui::dashboard_lines(&application, now, width, height);
            renderer.draw(&lines, width, height)?;
            last_lines = lines;
        }
        if application.quit {
            break;
        }

        if event::poll(Duration::from_millis(60))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    if application.is_note_input() {
                        handle_input_key(&mut application, &summarizer, key);
                    } else {
                        handle_running_key(&mut application, &summarizer, key, width, height);
                    }
                }
                _ => {}
            }
        }
    }

    let (width, height) = ui::terminal_size();
    let summary = ui::center_block(ui::summary_lines(&application), width, height);
    renderer.reset();
    renderer.draw(&summary, width, height)?;
    let mut out = io::stdout().lock();
    write!(out, "\r\n")?;
    out.flush()
}

fn handle_input_key(
    application: &mut app::App,
    summarizer: &ai::Summarizer,
    key: crossterm::event::KeyEvent,
) {
    let now = Instant::now();
    match key.code {
        KeyCode::Enter => {
            if let Some((id, text)) = application.submit_note_input(now) {
                application.mark_note_running(&id);
                summarizer.submit(vec![id], text);
            }
        }
        KeyCode::Esc => application.cancel_note_input(now),
        KeyCode::Backspace => application.input_backspace(),
        KeyCode::Delete => application.input_delete(),
        KeyCode::Left => application.input_left(),
        KeyCode::Right => application.input_right(),
        KeyCode::Home => application.input_home(),
        KeyCode::End => application.input_end(),
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            application.cancel_note_input(now);
        }
        KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            application.input_push_char(ch);
        }
        _ => {}
    }
}

fn handle_running_key(
    application: &mut app::App,
    summarizer: &ai::Summarizer,
    key: crossterm::event::KeyEvent,
    width: usize,
    height: usize,
) {
    let now = Instant::now();
    match key.code {
        KeyCode::Char(' ') => application.toggle_pause(now),
        KeyCode::Char('n') | KeyCode::Char('N') => application.begin_note_input(now),
        KeyCode::Char('q') | KeyCode::Char('Q') => application.quit_now(now),
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            application.quit_now(now);
        }
        KeyCode::Char('r') | KeyCode::Char('R') if application.is_break() => {
            if let Some((ids, text)) = application.retry_failed_notes() {
                summarizer.submit(ids, text);
            }
        }
        KeyCode::Left | KeyCode::Right if application.is_break() => {
            application.toggle_note_view();
        }
        KeyCode::Up if application.is_break() => {
            let max_scroll = ui::max_note_scroll(application, width, height);
            application.scroll_notes(true, max_scroll);
        }
        KeyCode::Down if application.is_break() => {
            let max_scroll = ui::max_note_scroll(application, width, height);
            application.scroll_notes(false, max_scroll);
        }
        _ => {}
    }
}
