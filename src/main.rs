mod app;
mod record;
mod term;
mod ui;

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
        renderer.draw(&ui::form_lines(&form, width), width, height)?;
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

    let sink = record::FileSink::new(record::data_dir().join("sessions.jsonl"))?;
    let settings = app::Settings::from_minutes(form.focus_min, form.break_min);
    let mut application = app::App::new(settings, Box::new(sink), Instant::now());

    while !application.quit {
        let now = Instant::now();
        application.tick(now);
        let (width, height) = ui::terminal_size();
        renderer.draw(
            &ui::dashboard_lines(&application, now, width),
            width,
            height,
        )?;
        if application.quit {
            break;
        }

        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                    KeyCode::Char(' ') => application.toggle_pause(Instant::now()),
                    KeyCode::Char('q') | KeyCode::Char('Q') => application.quit_now(Instant::now()),
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        application.quit_now(Instant::now())
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    let mut out = io::stdout().lock();
    write!(out, "\r\n")?;
    for line in ui::summary_lines(&application) {
        write!(out, "{line}\r\n")?;
    }
    out.flush()
}
