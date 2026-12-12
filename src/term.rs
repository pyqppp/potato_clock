use std::io::{self, Write};
use std::process::Command;

use crossterm::cursor::{Hide, Show};
use crossterm::execute;
use crossterm::style::ResetColor;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};

/// 终端原始模式与光标隐藏的守卫，正常退出或 panic 时都会恢复。
pub struct TerminalGuard;

impl TerminalGuard {
    pub fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut out = io::stdout();
        execute!(out, Hide)?;
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let mut out = io::stdout();
        let _ = execute!(out, Show, ResetColor);
        let _ = out.flush();
        let _ = disable_raw_mode();
    }
}

pub fn beep() {
    let mut out = io::stdout();
    let _ = out.write_all(b"\x07");
    let _ = out.flush();
}

/// 发送 macOS 系统通知。失败静默忽略，不影响主流程。
pub fn notify(title: &str, body: &str) {
    let escape = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
        "display notification \"{}\" with title \"{}\"",
        escape(body),
        escape(title)
    );
    let _ = Command::new("osascript").arg("-e").arg(script).spawn();
}
