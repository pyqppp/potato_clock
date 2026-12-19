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

    let data_dir = record::data_dir();
    let state = record::load_state(&data_dir);
    let initial_summary = state.summary.clone();
    let sink = record::ArchiveSink::new(&data_dir)?;
    let settings = app::Settings::from_minutes(form.focus_min, form.break_min);
    let summarizer = ai::Summarizer::from_default_config_with_summary(initial_summary);
    let mut application = app::App::with_state(
        settings,
        Box::new(sink),
        state,
        Some(data_dir),
        Instant::now(),
    );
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
        } else if application.show_stats {
            let lines = ui::stats_page_lines(&application, width, height);
            renderer.draw(&lines, width, height)?;
            last_lines = lines;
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
                    } else if application.show_stats {
                        handle_stats_key(&mut application, key, width, height);
                    } else {
                        handle_running_key(&mut application, &summarizer, key, width, height);
                    }
                }
                _ => {}
            }
        }
    }

    // 退出复盘页：展示本次与今日统计，支持切换查看 AI 提炼与原始随记后再退出。
    application.note_scroll = 0;
    renderer.reset();
    loop {
        while let Some(outcome) = summarizer.try_recv() {
            application.apply_note_outcome(outcome);
        }
        let (width, height) = ui::terminal_size();
        let review = ui::review_lines(&application, width, height);
        renderer.draw(&review, width, height)?;
        if event::poll(Duration::from_millis(80))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                    KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Enter | KeyCode::Esc => {
                        break;
                    }
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                    KeyCode::Left | KeyCode::Right => application.toggle_note_view(),
                    KeyCode::Up => {
                        let max_scroll = ui::max_secondary_scroll(&application, width, height, 9);
                        application.scroll_notes(true, max_scroll);
                    }
                    KeyCode::Down => {
                        let max_scroll = ui::max_secondary_scroll(&application, width, height, 9);
                        application.scroll_notes(false, max_scroll);
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }
    let mut out = io::stdout().lock();
    write!(out, "\r\n")?;
    out.flush()
}

fn handle_stats_key(
    application: &mut app::App,
    key: crossterm::event::KeyEvent,
    width: usize,
    height: usize,
) {
    let now = Instant::now();
    match key.code {
        KeyCode::Char('s') | KeyCode::Char('S') | KeyCode::Esc => application.toggle_stats(),
        KeyCode::Char('q') | KeyCode::Char('Q') => application.quit_now(now),
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            application.quit_now(now);
        }
        KeyCode::Left | KeyCode::Right => application.toggle_note_view(),
        KeyCode::Up => {
            let max_scroll = ui::max_secondary_scroll(application, width, height, 5);
            application.scroll_notes(true, max_scroll);
        }
        KeyCode::Down => {
            let max_scroll = ui::max_secondary_scroll(application, width, height, 5);
            application.scroll_notes(false, max_scroll);
        }
        _ => {}
    }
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
        KeyCode::Char('s') | KeyCode::Char('S') => application.toggle_stats(),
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
