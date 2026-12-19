//! 阶段切换彩虹波浪动画的循环预览（使用最新的 `src/wave.rs`）。
//!
//! 运行：`cargo run --example wave_transition`
//! 按 `q` / `Esc` / `Ctrl+C` 退出。

use std::io::{self, Write};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::style::ResetColor;
use crossterm::terminal::{
    Clear, ClearType, DisableLineWrap, EnableLineWrap, EnterAlternateScreen, LeaveAlternateScreen,
    disable_raw_mode, enable_raw_mode, size,
};

#[path = "../src/wave.rs"]
mod wave;

const GAP: Duration = Duration::from_millis(350);

struct PreviewGuard;

impl PreviewGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut out = io::stdout();
        execute!(
            out,
            EnterAlternateScreen,
            Hide,
            DisableLineWrap,
            Clear(ClearType::All)
        )?;
        out.flush()?;
        Ok(Self)
    }
}

impl Drop for PreviewGuard {
    fn drop(&mut self) {
        let mut out = io::stdout();
        let _ = execute!(out, ResetColor, EnableLineWrap, Show, LeaveAlternateScreen);
        let _ = out.flush();
        let _ = disable_raw_mode();
    }
}

fn quit_requested() -> io::Result<bool> {
    while event::poll(Duration::ZERO)? {
        if let Event::Key(key) = event::read()? {
            if key.kind != KeyEventKind::Press {
                continue;
            }
            let quit = matches!(
                key.code,
                KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc
            ) || (matches!(key.code, KeyCode::Char('c'))
                && key.modifiers.contains(KeyModifiers::CONTROL));
            if quit {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn main() -> io::Result<()> {
    let _guard = PreviewGuard::enter()?;

    loop {
        let (w, h) = size().unwrap_or((80, 24));
        let width = w.max(4) as usize;
        let height = h.max(2) as usize;

        wave::play(width, height, &[], &[])?;
        if quit_requested()? {
            return Ok(());
        }

        let gap_start = Instant::now();
        while gap_start.elapsed() < GAP {
            if quit_requested()? {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}
