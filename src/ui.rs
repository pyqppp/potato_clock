use std::io::{self, Write};
use std::time::Instant;

use crossterm::cursor::{MoveTo, MoveToColumn, MoveUp};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::queue;
use crossterm::style::Print;
use crossterm::terminal::{Clear, ClearType};
use unicode_width::UnicodeWidthChar;

use crate::app::{App, DEFAULT_BREAK_MINUTES, DEFAULT_FOCUS_MINUTES, MAX_MINUTES, MIN_MINUTES};
use crate::record::PhaseKind;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[92m";
const YELLOW: &str = "\x1b[93m";
const CYAN: &str = "\x1b[36m";
const BOLD_GREEN: &str = "\x1b[1;92m";

fn paint(text: impl std::fmt::Display, style: &str) -> String {
    format!("{style}{text}{RESET}")
}

pub fn terminal_size() -> (usize, usize) {
    let (width, height) = crossterm::terminal::size().unwrap_or((80, 24));
    (width.max(1) as usize, height.max(1) as usize)
}

/// 跳过 SGR 样式序列后的显示宽度。
fn width_of(text: &str) -> usize {
    let mut width = 0;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        width += UnicodeWidthChar::width(ch).unwrap_or(0);
    }
    width
}

/// 按显示宽度截断，中文按 2 列计算。只接受无样式文本，样式请在截断之后添加。
pub fn clip(text: &str, max_width: usize) -> String {
    debug_assert!(!text.contains('\x1b'), "clip 只接受无样式文本");
    if width_of(text) <= max_width {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let char_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + char_width > max_width {
            break;
        }
        out.push(ch);
        used += char_width;
    }
    out
}

fn clip_paint(text: &str, max_width: usize, style: &str) -> String {
    paint(clip(text, max_width), style)
}

/// 左右两段铺满一行；两段样式各自独立，宽度按无样式文本计算。
fn fit_segments(
    left_plain: &str,
    left_styled: &str,
    right_plain: &str,
    right_styled: &str,
    width: usize,
) -> String {
    let left_width = width_of(left_plain);
    let right_width = width_of(right_plain);
    if left_width + 1 + right_width <= width {
        let padding = width - left_width - right_width;
        format!("{left_styled}{}{right_styled}", " ".repeat(padding))
    } else if left_width <= width {
        left_styled.to_string()
    } else {
        clip(&format!("{left_plain} {right_plain}"), width)
    }
}

fn fit_plain_styled(plain: &str, styled: &str, width: usize) -> String {
    if width_of(plain) <= width {
        styled.to_string()
    } else {
        clip(plain, width)
    }
}

pub fn fmt_duration(duration: std::time::Duration) -> String {
    let total = duration.as_secs();
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

pub struct Renderer {
    last_lines: usize,
    last_size: Option<(usize, usize)>,
}

impl Renderer {
    pub fn new() -> Self {
        Self {
            last_lines: 0,
            last_size: None,
        }
    }

    /// 尺寸不变时原地覆盖上一块内容。尺寸变化时，不同终端对旧行的重排方式不一致
    /// （Terminal.app 与 iTerm2 就不同），无法可靠推算旧块位置，直接清屏后从左上角重画。
    pub fn draw(&mut self, lines: &[String], width: usize, height: usize) -> io::Result<()> {
        let width = width.max(1);
        let height = height.max(1);
        let size = (width, height);
        let resized = self.last_size.is_some_and(|prev| prev != size);

        let mut out = io::stdout().lock();
        if resized {
            // 从左上角向下清除整屏。相比 Clear(All)，iTerm2 不会把被清掉的内容写入回滚历史。
            queue!(out, MoveTo(0, 0), Clear(ClearType::FromCursorDown))?;
            self.last_lines = 0;
        } else if self.last_lines > 0 {
            // 上一帧最后一行没有换行，光标仍在最后一行上，因此只回退 rows-1。
            let up = self.last_lines.saturating_sub(1).min(u16::MAX as usize) as u16;
            queue!(out, MoveUp(up))?;
        }
        queue!(out, MoveToColumn(0))?;

        for (index, line) in lines.iter().enumerate() {
            queue!(out, Clear(ClearType::CurrentLine), Print(line))?;
            if index + 1 < lines.len() {
                queue!(out, Print("\r\n"))?;
            }
        }

        self.last_lines = lines.len();
        self.last_size = Some(size);
        out.flush()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Focus,
    Break,
}

#[derive(Debug)]
pub struct Form {
    pub focus_min: u64,
    pub break_min: u64,
    field: Field,
    edit: Option<String>,
    pub error: Option<String>,
}

impl Form {
    pub fn new() -> Self {
        Self {
            focus_min: DEFAULT_FOCUS_MINUTES,
            break_min: DEFAULT_BREAK_MINUTES,
            field: Field::Focus,
            edit: None,
            error: None,
        }
    }

    fn current_value(&self) -> u64 {
        match self.field {
            Field::Focus => self.focus_min,
            Field::Break => self.break_min,
        }
    }

    fn set_current(&mut self, value: u64) {
        match self.field {
            Field::Focus => self.focus_min = value,
            Field::Break => self.break_min = value,
        }
    }

    fn displayed_value(&self, field: Field) -> u64 {
        if self.field == field
            && let Some(edit) = &self.edit
            && let Ok(value) = edit.parse::<u64>()
        {
            return value;
        }
        match field {
            Field::Focus => self.focus_min,
            Field::Break => self.break_min,
        }
    }

    fn select(&mut self, field: Field) {
        let _ = self.commit_edit();
        self.field = field;
        self.edit = None;
        self.error = None;
    }

    fn nudge(&mut self, direction: i64, large_step: bool) {
        let _ = self.commit_edit();
        let step = if large_step { 5 } else { 1 };
        let next = self.current_value() as i64 + direction * step;
        self.set_current((next as u64).clamp(MIN_MINUTES, MAX_MINUTES));
        self.edit = None;
        self.error = None;
    }

    fn push_digit(&mut self, digit: char) {
        match &mut self.edit {
            Some(buffer) if buffer.len() < 3 => buffer.push(digit),
            Some(buffer) => {
                buffer.clear();
                buffer.push(digit);
            }
            None => self.edit = Some(digit.to_string()),
        }
        self.error = None;
    }

    fn backspace(&mut self) {
        if let Some(buffer) = &mut self.edit {
            buffer.pop();
            if buffer.is_empty() {
                self.edit = None;
            }
        }
        self.error = None;
    }

    fn commit_edit(&mut self) -> bool {
        let Some(text) = self.edit.take() else {
            return true;
        };
        match text.parse::<u64>() {
            Ok(value) if (MIN_MINUTES..=MAX_MINUTES).contains(&value) => {
                self.set_current(value);
                self.error = None;
                true
            }
            _ => {
                self.error = Some(format!(
                    "错误：时长需在 {MIN_MINUTES} 到 {MAX_MINUTES} 分钟之间"
                ));
                self.edit = Some(text);
                false
            }
        }
    }

    fn value_text(&self, field: Field) -> String {
        if self.field == field
            && let Some(edit) = &self.edit
        {
            return format!("{edit}_");
        }
        self.displayed_value(field).to_string()
    }

    fn long_break_minutes(&self) -> u64 {
        self.displayed_value(Field::Focus) + self.displayed_value(Field::Break)
    }
}

pub enum FormAction {
    Continue,
    Start,
    Quit,
}

pub fn handle_form_key(form: &mut Form, key: KeyEvent) -> FormAction {
    if key.kind != KeyEventKind::Press {
        return FormAction::Continue;
    }
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    match key.code {
        KeyCode::Up => form.select(Field::Focus),
        KeyCode::Down => form.select(Field::Break),
        KeyCode::Left => form.nudge(-1, shift),
        KeyCode::Right => form.nudge(1, shift),
        KeyCode::Char(ch) if ch.is_ascii_digit() => form.push_digit(ch),
        KeyCode::Backspace => form.backspace(),
        KeyCode::Enter => {
            if form.commit_edit() {
                return FormAction::Start;
            }
        }
        KeyCode::Esc => return FormAction::Quit,
        KeyCode::Char('q') | KeyCode::Char('Q') => return FormAction::Quit,
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            return FormAction::Quit;
        }
        _ => {}
    }
    FormAction::Continue
}

fn field_line(label: &str, value: &str, selected: bool, width: usize) -> String {
    let marker = if selected { "> " } else { "  " };
    let plain = clip(&format!("{marker}{label}：{value}"), width);
    if selected { paint(plain, BOLD) } else { plain }
}

pub fn form_lines(form: &Form, width: usize) -> Vec<String> {
    let mut lines = vec![
        clip_paint("番茄钟  设置单次时长", width, BOLD),
        field_line(
            "专注时长（分钟）",
            &form.value_text(Field::Focus),
            form.field == Field::Focus,
            width,
        ),
        field_line(
            "休息时长（分钟）",
            &form.value_text(Field::Break),
            form.field == Field::Break,
            width,
        ),
        clip_paint(
            "  上下键切换字段   左右键调整 1 分钟   Shift+左右键调整 5 分钟",
            width,
            DIM,
        ),
        clip_paint("  数字键直接输入   回车开始   q 退出", width, DIM),
    ];

    match &form.error {
        Some(error) => lines.push(clip_paint(&format!("  {error}"), width, RED)),
        None => lines.push(clip_paint(
            &format!(
                "  长休息自动取 专注 + 休息 = {} 分钟",
                form.long_break_minutes()
            ),
            width,
            DIM,
        )),
    }
    lines
}

fn progress_line(app: &App, now: Instant, width: usize) -> String {
    const PARTIALS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let percent = app.percent(now);
    let remaining = fmt_duration(app.remaining(now));
    let suffix_plain = format!(" {percent:>5.1}%   剩余 {remaining}");
    let suffix_styled = format!(" {BOLD}{percent:>5.1}%{RESET}   剩余 {BOLD}{remaining}{RESET}");
    let bar_slots = width.saturating_sub(2 + width_of(&suffix_plain));

    if bar_slots < 8 {
        return clip(&format!("{percent:.1}% 剩余 {remaining}"), width);
    }

    let bar_width = bar_slots.min(60);
    let eighths = (bar_width as f64 * 8.0 * percent / 100.0).floor() as usize;
    let full = (eighths / 8).min(bar_width);
    let partial = if full < bar_width {
        PARTIALS[eighths % 8]
    } else {
        ""
    };
    let empty = bar_width.saturating_sub(full + usize::from(!partial.is_empty()));
    let bar_style = if app.is_paused() {
        YELLOW
    } else if app.phase.kind == PhaseKind::Focus {
        GREEN
    } else {
        CYAN
    };
    let filled = format!("{}{}", "█".repeat(full), partial);
    let bar = format!("{}{}", paint(filled, bar_style), "░".repeat(empty));
    format!("[{bar}]{suffix_styled}")
}

pub fn dashboard_lines(app: &App, now: Instant, width: usize) -> Vec<String> {
    let mut lines = Vec::with_capacity(6);

    let header_right_plain = format!(
        "第 {} 轮 · 第 {}/{} 次专注",
        app.cycle, app.phase.focus_in_cycle, app.settings.focus_per_cycle
    );
    lines.push(fit_segments(
        "番茄钟",
        &paint("番茄钟", BOLD),
        &header_right_plain,
        &paint(&header_right_plain, BOLD),
        width,
    ));

    let (status, status_style) = if app.is_paused() {
        ("已暂停", YELLOW)
    } else if app.phase.kind == PhaseKind::Focus {
        ("进行中", GREEN)
    } else {
        ("进行中", CYAN)
    };
    let phase_left_plain = format!("阶段：{} · {status}", app.phase.kind.label());
    let phase_left_styled = format!(
        "阶段：{} · {}",
        app.phase.kind.label(),
        paint(status, status_style)
    );
    let start_plain = format!("开始 {}", app.phase.started_at.format("%H:%M:%S"));
    let start_styled = format!(
        "开始 {}",
        paint(app.phase.started_at.format("%H:%M:%S"), BOLD)
    );
    lines.push(fit_segments(
        &phase_left_plain,
        &phase_left_styled,
        &start_plain,
        &start_styled,
        width,
    ));

    lines.push(progress_line(app, now, width));

    let focus_label = if app.phase.kind == PhaseKind::Focus {
        "本阶段已专注"
    } else {
        "本阶段已休息"
    };
    let elapsed = fmt_duration(app.elapsed_net(now));
    let paused = fmt_duration(app.paused_total(now));
    let end = app.projected_end(now).format("%H:%M:%S");
    let (stats_plain, stats_styled) = if width < 64 {
        (
            format!("{focus_label} {elapsed}   |   暂停 {paused}"),
            format!(
                "{focus_label} {}   |   暂停 {}",
                paint(&elapsed, BOLD),
                paint(&paused, BOLD)
            ),
        )
    } else {
        (
            format!("{focus_label} {elapsed}   |   暂停累计 {paused}   |   预计结束 {end}"),
            format!(
                "{focus_label} {}   |   暂停累计 {}   |   预计结束 {}",
                paint(&elapsed, BOLD),
                paint(&paused, BOLD),
                paint(&end, BOLD)
            ),
        )
    };
    lines.push(fit_plain_styled(&stats_plain, &stats_styled, width));

    lines.push(clip_paint("空格 暂停/继续   q 结束", width, DIM));

    if let Some(warn) = &app.warn {
        lines.push(clip_paint(&format!("警告：{warn}"), width, RED));
    } else if let Some(banner) = app.banner_text(now) {
        lines.push(clip_paint(banner, width, BOLD_GREEN));
    } else {
        // 保证运行界面始终占 6 行，便于尺寸变化时整块覆盖。
        lines.push(String::new());
    }

    lines
}

pub fn summary_lines(app: &App) -> Vec<String> {
    let mut lines = vec![format!(
        "本次运行：专注完成 {} 次 · {}   |   休息完成 {} 次 · {}",
        paint(app.focus_completed, BOLD),
        paint(fmt_duration(app.focus_secs), BOLD),
        paint(app.break_completed, BOLD),
        paint(fmt_duration(app.break_secs), BOLD)
    )];
    if let Some(warn) = &app.warn {
        lines.push(paint(format!("警告：{warn}"), RED));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_respects_double_width_chars() {
        assert_eq!(clip("番茄钟", 10), "番茄钟");
        assert_eq!(clip("番茄钟", 4), "番茄");
        assert_eq!(clip("abc", 2), "ab");
        // 宽度只剩 1 时放不下中文，直接截断。
        assert_eq!(clip("番a", 1), "");
    }

    #[test]
    fn width_ignores_ansi_styles() {
        assert_eq!(width_of("\x1b[1m番茄\x1b[0m"), 4);
        assert_eq!(width_of("\x1b[1;32mabc\x1b[0m"), 3);
    }

    #[test]
    fn duration_formatting() {
        use std::time::Duration;
        assert_eq!(fmt_duration(Duration::from_secs(0)), "00:00");
        assert_eq!(fmt_duration(Duration::from_secs(65)), "01:05");
        assert_eq!(fmt_duration(Duration::from_secs(3725)), "1:02:05");
    }

    #[test]
    fn form_digits_and_commit() {
        use crossterm::event::KeyCode;

        let mut form = Form::new();
        for digit in ['3', '0'] {
            let key = KeyEvent::new(KeyCode::Char(digit), KeyModifiers::NONE);
            assert!(matches!(
                handle_form_key(&mut form, key),
                FormAction::Continue
            ));
        }
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert!(matches!(
            handle_form_key(&mut form, enter),
            FormAction::Start
        ));
        assert_eq!(form.focus_min, 30);
        assert_eq!(form.break_min, DEFAULT_BREAK_MINUTES);
    }

    #[test]
    fn form_rejects_out_of_range() {
        use crossterm::event::KeyCode;

        let mut form = Form::new();
        let key = KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE);
        handle_form_key(&mut form, key);
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert!(matches!(
            handle_form_key(&mut form, enter),
            FormAction::Continue
        ));
        assert!(form.error.is_some());
        assert_eq!(form.focus_min, DEFAULT_FOCUS_MINUTES);
    }

    #[test]
    fn form_nudges_and_switches_fields() {
        use crossterm::event::KeyCode;

        let mut form = Form::new();
        let right = KeyEvent::new(KeyCode::Right, KeyModifiers::NONE);
        handle_form_key(&mut form, right);
        assert_eq!(form.focus_min, DEFAULT_FOCUS_MINUTES + 1);

        let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        handle_form_key(&mut form, down);
        let shift_left = KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT);
        handle_form_key(&mut form, shift_left);
        assert_eq!(form.break_min, MIN_MINUTES);
    }

    #[test]
    fn dashboard_lines_fit_terminal_width() {
        let mut app = App::new(
            crate::app::Settings::from_minutes(25, 5),
            Box::new(NoopSink),
            Instant::now(),
        );
        let now = Instant::now();
        for width in [20usize, 40, 80, 120] {
            for line in dashboard_lines(&app, now, width) {
                assert!(width_of(&line) <= width, "line wider than {width}: {line}");
            }
        }
        for line in form_lines(&Form::new(), 40) {
            assert!(width_of(&line) <= 40);
        }
        app.tick(now);
    }

    #[test]
    fn progress_line_reflects_percent() {
        use std::time::Duration;

        let t0 = Instant::now();
        let app = App::new(
            crate::app::Settings::from_minutes(25, 5),
            Box::new(NoopSink),
            t0,
        );
        let lines = dashboard_lines(&app, t0 + Duration::from_secs(750), 80);
        let progress = &lines[2];
        assert!(progress.contains("50.0%"), "{progress}");
        let filled = progress.chars().filter(|ch| *ch == '█').count();
        assert!(filled > 0 && filled < 60, "filled={filled}");

        let narrow = dashboard_lines(&app, t0 + Duration::from_secs(750), 30);
        for line in &narrow {
            assert!(width_of(line) <= 30, "line wider than 30: {line}");
        }
    }

    #[test]
    fn dashboard_has_fixed_height() {
        let app = App::new(
            crate::app::Settings::from_minutes(25, 5),
            Box::new(NoopSink),
            Instant::now(),
        );
        assert_eq!(dashboard_lines(&app, Instant::now(), 80).len(), 6);
        assert_eq!(form_lines(&Form::new(), 80).len(), 6);
    }

    struct NoopSink;

    impl crate::record::SessionSink for NoopSink {
        fn write(&mut self, _record: &crate::record::SessionRecord) -> io::Result<()> {
            Ok(())
        }
    }
}
