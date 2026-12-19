use std::f64::consts::TAU;
use std::io::{self, Write};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use chrono::Local;
use crossterm::cursor::{MoveTo, MoveToColumn, MoveUp};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::queue;
use crossterm::style::Print;
use crossterm::terminal::{Clear, ClearType};
use unicode_width::UnicodeWidthChar;

use crate::app::{
    App, DEFAULT_BREAK_MINUTES, DEFAULT_FOCUS_MINUTES, MAX_MINUTES, MIN_MINUTES, NoteView,
};
use crate::record::PhaseKind;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";

#[derive(Clone, Copy)]
struct Rgb(u8, u8, u8);

impl Rgb {
    fn fg(self) -> String {
        format!("\x1b[38;2;{};{};{}m", self.0, self.1, self.2)
    }

    fn bold_fg(self) -> String {
        format!("\x1b[1;38;2;{};{};{}m", self.0, self.1, self.2)
    }

    fn lerp(self, other: Self, t: f64) -> Self {
        let t = t.clamp(0.0, 1.0);
        let r = (self.0 as f64 + (other.0 as f64 - self.0 as f64) * t).round() as u8;
        let g = (self.1 as f64 + (other.1 as f64 - self.1 as f64) * t).round() as u8;
        let b = (self.2 as f64 + (other.2 as f64 - self.2 as f64) * t).round() as u8;
        Self(r, g, b)
    }
}

// 较亮色调的明快彩色调色板
const C_WHITE: Rgb = Rgb(250, 250, 255);
const C_MUTED: Rgb = Rgb(168, 178, 198);
const C_BORDER_DIM: Rgb = Rgb(110, 122, 145);

const C_FOCUS_A: Rgb = Rgb(255, 123, 84); // 暖阳珊瑚橙
const C_FOCUS_B: Rgb = Rgb(255, 198, 92); // 琥珀金

const C_BREAK_A: Rgb = Rgb(46, 213, 175); // 薄荷青
const C_BREAK_B: Rgb = Rgb(86, 207, 225); // 晴空蓝

const C_LONG_A: Rgb = Rgb(192, 132, 252); // 薰衣草紫
const C_LONG_B: Rgb = Rgb(255, 158, 187); // 樱花粉

const C_PAUSE_A: Rgb = Rgb(255, 209, 102); // 柔和琥珀
const C_PAUSE_B: Rgb = Rgb(168, 218, 220); // 浅灰蓝

const C_GREEN: Rgb = Rgb(110, 231, 183); // 翡翠绿
const C_RED: Rgb = Rgb(255, 118, 118); // 亮珊瑚红
const C_CYAN: Rgb = Rgb(103, 232, 249); // 亮青色

// 标题图标必须是宽度为 2 的标准 emoji。带 VS16 的 ☀️ 会被终端按 2 列渲染，
// 而宽度计算按 1 列，导致顶边多出一列、与右侧竖线错开。
const ICON_FOCUS: &str = "🍅";
const ICON_SHORT_BREAK: &str = "🌿";
const ICON_LONG_BREAK: &str = "🌸";

const RAINBOW_RGB: [Rgb; 6] = [
    Rgb(255, 123, 123),
    Rgb(255, 198, 92),
    Rgb(110, 231, 183),
    Rgb(103, 232, 249),
    Rgb(147, 197, 253),
    Rgb(216, 180, 254),
];

fn paint_rgb(text: impl std::fmt::Display, color: Rgb, bold: bool) -> String {
    if bold {
        format!("{}{text}{RESET}", color.bold_fg())
    } else {
        format!("{}{text}{RESET}", color.fg())
    }
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn breath_factor(now_ms: i64, period_ms: f64) -> f64 {
    let phase = ((now_ms as f64) / period_ms) * TAU;
    (phase.sin() + 1.0) * 0.5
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
        left_plain.to_string()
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

fn center_line(plain: &str, styled: &str, width: usize) -> String {
    let w = width_of(plain);
    if w >= width {
        return fit_plain_styled(plain, styled, width);
    }
    let left_pad = (width - w) / 2;
    format!("{}{styled}", " ".repeat(left_pad))
}

/// 运行界面的最大内容宽度；卡片、随记列表与提示都限制在同一列宽内居中。
const DASHBOARD_MAX_WIDTH: usize = 72;

fn dashboard_width(width: usize) -> usize {
    width.saturating_sub(1).min(DASHBOARD_MAX_WIDTH)
}

fn center_ansi(line: &str, width: usize) -> String {
    let w = width_of(line);
    if w == 0 || w >= width {
        return line.to_string();
    }
    let left_pad = (width - w) / 2;
    format!("{}{line}", " ".repeat(left_pad))
}

pub fn center_vertically(lines: Vec<String>, height: usize) -> Vec<String> {
    if lines.len() >= height {
        return lines;
    }
    let top = (height - lines.len()) / 2;
    let mut out = vec![String::new(); top];
    out.extend(lines);
    out
}

pub fn center_block(lines: Vec<String>, width: usize, height: usize) -> Vec<String> {
    let centered = lines
        .iter()
        .map(|line| center_ansi(line, width))
        .collect::<Vec<_>>();
    center_vertically(centered, height)
}

fn box_row(inner_plain: &str, inner_styled: &str, box_width: usize, border_color: Rgb) -> String {
    if box_width < 4 {
        return fit_plain_styled(inner_plain, inner_styled, box_width);
    }
    let inner_w = box_width - 4;
    let w = width_of(inner_styled);
    let content = if w > inner_w {
        // 内容超宽时截断，保证边框不被挤出终端宽度
        fit_plain_styled(inner_plain, inner_styled, inner_w)
    } else {
        format!("{inner_styled}{}", " ".repeat(inner_w - w))
    };
    let b = border_color.fg();
    format!("{b}│{RESET} {content} {b}│{RESET}")
}

fn box_top(title_plain: &str, title_styled: &str, box_width: usize, border_color: Rgb) -> String {
    if box_width < 4 {
        return clip(title_plain, box_width);
    }
    let b = border_color.fg();
    let title_w = width_of(title_plain);
    if title_w == 0 {
        return format!("{b}╭{}╮{RESET}", "─".repeat(box_width - 2));
    }
    let inner_w = box_width - 2;
    if title_w + 2 <= inner_w {
        // 合计宽度：╭(1) + ─(1) + 标题 + 虚线段 + ╮(1) = box_width
        let right_dashes = inner_w - title_w - 1;
        format!(
            "{b}╭─{RESET}{title_styled}{b}{}╮{RESET}",
            "─".repeat(right_dashes)
        )
    } else {
        format!("{b}╭{}╮{RESET}", "─".repeat(inner_w))
    }
}

fn box_bottom(box_width: usize, border_color: Rgb) -> String {
    if box_width < 4 {
        return String::new();
    }
    let b = border_color.fg();
    format!("{b}╰{}╯{RESET}", "─".repeat(box_width - 2))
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

    /// 外部覆盖屏幕内容（如切换动画）后，下次绘制重新清屏。
    pub fn reset(&mut self) {
        self.last_lines = 0;
        self.last_size = None;
    }

    pub fn draw(&mut self, lines: &[String], width: usize, height: usize) -> io::Result<()> {
        let width = width.max(1);
        let height = height.max(1);
        let size = (width, height);
        let mut out = io::stdout().lock();

        if self.last_size != Some(size) {
            queue!(out, Clear(ClearType::All), MoveTo(0, 0))?;
            self.last_lines = 0;
        } else if self.last_lines > 0 {
            if self.last_lines > 1 {
                queue!(out, MoveUp((self.last_lines - 1) as u16))?;
            }
            queue!(out, MoveToColumn(0))?;
        }

        let visible_count = lines.len().min(height);
        for (index, line) in lines.iter().take(visible_count).enumerate() {
            if index > 0 {
                queue!(out, Print("\r\n"))?;
            }
            queue!(out, Print(line), Clear(ClearType::UntilNewLine))?;
        }

        if self.last_lines > visible_count {
            let extra = self.last_lines - visible_count;
            for _ in 0..extra {
                queue!(out, Print("\r\n"), Clear(ClearType::UntilNewLine))?;
            }
            queue!(out, MoveUp(extra as u16), MoveToColumn(0))?;
        }

        out.flush()?;
        self.last_lines = visible_count;
        self.last_size = Some(size);
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Focus,
    Break,
}

#[derive(Debug, Clone)]
pub struct Form {
    pub focus_min: u64,
    pub break_min: u64,
    pub selected: Field,
    digits: String,
    pub error: Option<String>,
}

impl Form {
    pub fn new() -> Self {
        Self {
            focus_min: DEFAULT_FOCUS_MINUTES,
            break_min: DEFAULT_BREAK_MINUTES,
            selected: Field::Focus,
            digits: String::new(),
            error: None,
        }
    }

    fn current_mut(&mut self) -> &mut u64 {
        match self.selected {
            Field::Focus => &mut self.focus_min,
            Field::Break => &mut self.break_min,
        }
    }

    fn current_val(&self) -> u64 {
        match self.selected {
            Field::Focus => self.focus_min,
            Field::Break => self.break_min,
        }
    }

    fn commit_digits(&mut self) -> bool {
        if self.digits.is_empty() {
            return true;
        }
        let Ok(value) = self.digits.parse::<u64>() else {
            self.error = Some(format!(
                "请输入 {MIN_MINUTES} 到 {MAX_MINUTES} 之间的分钟数"
            ));
            return false;
        };
        if !(MIN_MINUTES..=MAX_MINUTES).contains(&value) {
            self.error = Some(format!("范围限制：{MIN_MINUTES}–{MAX_MINUTES} 分钟"));
            return false;
        }
        *self.current_mut() = value;
        self.digits.clear();
        self.error = None;
        true
    }

    fn select(&mut self, field: Field) {
        if self.selected != field && self.commit_digits() {
            self.selected = field;
        }
    }

    fn nudge(&mut self, delta: i64) {
        if !self.commit_digits() {
            return;
        }
        let next =
            (self.current_val() as i64 + delta).clamp(MIN_MINUTES as i64, MAX_MINUTES as i64);
        *self.current_mut() = next as u64;
        self.error = None;
    }

    fn push_digit(&mut self, ch: char) {
        if self.digits.len() >= 3 {
            return;
        }
        self.digits.push(ch);
        self.error = None;
    }

    fn pop_digit(&mut self) {
        self.digits.pop();
        self.error = None;
    }

    fn display_value(&self, field: Field) -> String {
        if self.selected == field && !self.digits.is_empty() {
            format!("{}_", self.digits)
        } else {
            match field {
                Field::Focus => format!("{:>2}", self.focus_min),
                Field::Break => format!("{:>2}", self.break_min),
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormAction {
    Continue,
    Start,
    Quit,
}

pub fn handle_form_key(form: &mut Form, key: KeyEvent) -> FormAction {
    if key.kind != KeyEventKind::Press {
        return FormAction::Continue;
    }
    match key.code {
        KeyCode::Up => form.select(Field::Focus),
        KeyCode::Down => form.select(Field::Break),
        KeyCode::Tab => {
            let next = if form.selected == Field::Focus {
                Field::Break
            } else {
                Field::Focus
            };
            form.select(next);
        }
        KeyCode::Left => form.nudge(-1),
        KeyCode::Right => form.nudge(1),
        KeyCode::Backspace => form.pop_digit(),
        KeyCode::Enter => {
            if form.commit_digits() {
                return FormAction::Start;
            }
        }
        KeyCode::Char('q') | KeyCode::Char('Q') => return FormAction::Quit,
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            return FormAction::Quit;
        }
        KeyCode::Char(ch) if ch.is_ascii_digit() => form.push_digit(ch),
        _ => {}
    }
    FormAction::Continue
}

pub fn form_lines(form: &Form, width: usize) -> Vec<String> {
    let now_ms = now_millis();
    let b = breath_factor(now_ms, 2400.0);
    let accent = C_FOCUS_A.lerp(C_FOCUS_B, b);
    let card_w = width.saturating_sub(1).min(54);

    let mut lines = Vec::new();

    let title_plain = " 🍅 POTATO CLOCK · 专注时钟 ";
    let title_styled = format!(
        " {} ",
        paint_rgb("🍅 POTATO CLOCK · 专注时钟", accent, true)
    );
    lines.push(center_line(
        &box_top(title_plain, title_plain, card_w, accent),
        &box_top(title_plain, &title_styled, card_w, accent),
        width,
    ));

    let sub_plain = "把时间切成温柔的块，一次只做一件事";
    let sub_styled = paint_rgb(sub_plain, C_MUTED, false);
    lines.push(center_line(
        &box_row(sub_plain, sub_plain, card_w, accent),
        &box_row(sub_plain, &sub_styled, card_w, accent),
        width,
    ));

    lines.push(center_line(
        &box_row("", "", card_w, accent),
        &box_row("", "", card_w, accent),
        width,
    ));

    // Focus field
    let f_sel = form.selected == Field::Focus;
    let f_val = form.display_value(Field::Focus);
    let f_plain = format!(
        " {} 专注时长      ◀  {f_val} 分钟  ▶",
        if f_sel { "✦" } else { " " }
    );
    let f_styled = if f_sel {
        format!(
            " {} {}    {}  {}  {}",
            paint_rgb("✦", C_FOCUS_B, true),
            paint_rgb("专注时长", C_WHITE, true),
            paint_rgb("◀", C_FOCUS_A, false),
            paint_rgb(format!("{f_val} 分钟"), C_FOCUS_B, true),
            paint_rgb("▶", C_FOCUS_A, false),
        )
    } else {
        format!(
            "   {}    {}  {}  {}",
            paint_rgb("专注时长", C_MUTED, false),
            paint_rgb("◀", C_BORDER_DIM, false),
            paint_rgb(format!("{f_val} 分钟"), C_WHITE, false),
            paint_rgb("▶", C_BORDER_DIM, false),
        )
    };
    lines.push(center_line(
        &box_row(&f_plain, &f_plain, card_w, accent),
        &box_row(&f_plain, &f_styled, card_w, accent),
        width,
    ));

    // Break field
    let b_sel = form.selected == Field::Break;
    let b_val = form.display_value(Field::Break);
    let b_plain = format!(
        " {} 休息时长      ◀  {b_val} 分钟  ▶",
        if b_sel { "✦" } else { " " }
    );
    let b_styled = if b_sel {
        format!(
            " {} {}    {}  {}  {}",
            paint_rgb("✦", C_BREAK_A, true),
            paint_rgb("休息时长", C_WHITE, true),
            paint_rgb("◀", C_BREAK_B, false),
            paint_rgb(format!("{b_val} 分钟"), C_BREAK_A, true),
            paint_rgb("▶", C_BREAK_B, false),
        )
    } else {
        format!(
            "   {}    {}  {}  {}",
            paint_rgb("休息时长", C_MUTED, false),
            paint_rgb("◀", C_BORDER_DIM, false),
            paint_rgb(format!("{b_val} 分钟"), C_WHITE, false),
            paint_rgb("▶", C_BORDER_DIM, false),
        )
    };
    lines.push(center_line(
        &box_row(&b_plain, &b_plain, card_w, accent),
        &box_row(&b_plain, &b_styled, card_w, accent),
        width,
    ));

    lines.push(center_line(
        &box_row("", "", card_w, accent),
        &box_row("", "", card_w, accent),
        width,
    ));

    if let Some(err) = &form.error {
        let e_plain = format!("⚠ {err}");
        let e_styled = paint_rgb(&e_plain, C_RED, true);
        lines.push(center_line(
            &box_row(&e_plain, &e_plain, card_w, accent),
            &box_row(&e_plain, &e_styled, card_w, accent),
            width,
        ));
    } else {
        let hint_plain = "↑↓ 切换  ·  ←→/数字 调节  ·  Enter 开始  ·  Q 退出";
        let hint_styled = paint_rgb(hint_plain, C_MUTED, false);
        lines.push(center_line(
            &box_row(hint_plain, hint_plain, card_w, accent),
            &box_row(hint_plain, &hint_styled, card_w, accent),
            width,
        ));
    }

    lines.push(center_line(
        &box_bottom(card_w, accent),
        &box_bottom(card_w, accent),
        width,
    ));

    lines
}

fn theme_colors(app: &App, now_ms: i64) -> (Rgb, Rgb, Rgb) {
    if app.is_paused() {
        let b = breath_factor(now_ms, 3000.0);
        return (C_PAUSE_A, C_PAUSE_B, C_PAUSE_A.lerp(C_PAUSE_B, b));
    }
    match app.phase.kind {
        PhaseKind::Focus => {
            let b = breath_factor(now_ms, 2200.0);
            (C_FOCUS_A, C_FOCUS_B, C_FOCUS_A.lerp(C_FOCUS_B, b))
        }
        PhaseKind::ShortBreak => {
            let b = breath_factor(now_ms, 2800.0);
            (C_BREAK_A, C_BREAK_B, C_BREAK_A.lerp(C_BREAK_B, b))
        }
        PhaseKind::LongBreak => {
            let b = breath_factor(now_ms, 3200.0);
            (C_LONG_A, C_LONG_B, C_LONG_A.lerp(C_LONG_B, b))
        }
    }
}

fn pulse_orb(now_ms: i64, paused: bool) -> &'static str {
    if paused {
        return "⏸";
    }
    let idx = ((now_ms / 350) % 4) as usize;
    ["✦", "✧", "✶", "✧"][idx]
}

fn smooth_bar(
    percent: f64,
    bar_width: usize,
    c1: Rgb,
    c2: Rgb,
    now_ms: i64,
    paused: bool,
) -> String {
    if bar_width == 0 {
        return String::new();
    }
    let frac = (percent / 100.0).clamp(0.0, 1.0);
    let exact_cells = frac * (bar_width as f64);
    let full_cells = exact_cells.floor() as usize;
    let rem = exact_cells - (full_cells as f64);
    let partials = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];
    let partial_idx = (rem * 8.0).floor() as usize;

    let shimmer_pos = if paused {
        -10.0
    } else {
        ((now_ms % 2200) as f64 / 2200.0) * (bar_width as f64 + 6.0) - 3.0
    };

    let mut out = String::new();
    for i in 0..bar_width {
        let t = if bar_width > 1 {
            i as f64 / (bar_width - 1) as f64
        } else {
            0.0
        };
        let mut color = c1.lerp(c2, t);
        let dist = (i as f64 - shimmer_pos).abs();
        if dist < 2.2 {
            let boost = (1.0 - dist / 2.2) * 0.45;
            color = color.lerp(C_WHITE, boost);
        }

        if i < full_cells {
            out.push_str(&format!("{}█{RESET}", color.fg()));
        } else if i == full_cells && partial_idx > 0 && full_cells < bar_width {
            out.push_str(&format!("{}{}{RESET}", color.fg(), partials[partial_idx]));
        } else {
            out.push_str(&format!("{}░{RESET}", C_BORDER_DIM.fg()));
        }
    }
    out
}

fn progress_line(app: &App, now: Instant, width: usize) -> String {
    let now_ms = now_millis();
    let percent = app.percent(now);
    let pct_int = percent.round() as u64;
    let remaining = fmt_duration(app.remaining(now));
    let elapsed = fmt_duration(app.elapsed_net(now));
    let (c1, c2, _) = theme_colors(app, now_ms);

    let prefix_plain = format!(" {pct_int:>3}% ");
    let suffix_plain = format!(" {elapsed} / 剩余 {remaining}");
    let overhead = width_of(&prefix_plain) + width_of(&suffix_plain) + 2;
    let bar_width = width.saturating_sub(overhead).max(8);

    let bar = smooth_bar(percent, bar_width, c1, c2, now_ms, app.is_paused());
    let prefix_styled = paint_rgb(&prefix_plain, c2, true);
    let suffix_styled = format!(
        " {} {} {}",
        paint_rgb(&elapsed, C_MUTED, false),
        paint_rgb("· 剩余", C_MUTED, false),
        paint_rgb(&remaining, C_WHITE, true)
    );
    let full_plain = format!("{prefix_plain}[{}]{suffix_plain}", "█".repeat(bar_width));
    let full_styled = format!("{prefix_styled}{bar}{suffix_styled}");
    fit_plain_styled(&full_plain, &full_styled, width)
}

#[derive(Clone, Copy)]
enum ItemStyle {
    Normal,
    Error,
    Rainbow,
}

fn rainbow_blink(text: &str, now_ms: i64) -> String {
    let step = (now_ms / 180).max(0) as usize;
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        let color = RAINBOW_RGB[(step + idx) % RAINBOW_RGB.len()];
        out.push_str(&format!("{BOLD}{}{ch}{RESET}", color.fg()));
    }
    out
}

fn wrap_display(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }
    let mut out = Vec::new();
    for raw in text.lines() {
        if raw.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut line = String::new();
        let mut used = 0;
        for ch in raw.chars() {
            let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + cw > width && !line.is_empty() {
                out.push(line);
                line = String::new();
                used = 0;
            }
            line.push(ch);
            used += cw;
        }
        out.push(line);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn numbered_lines(
    index: usize,
    text: &str,
    style: ItemStyle,
    width: usize,
    now_ms: i64,
) -> Vec<String> {
    let prefix = format!(" {index}. ");
    let prefix_width = width_of(&prefix);
    let content_width = width.saturating_sub(prefix_width).max(1);
    let wrapped = wrap_display(text, content_width);
    let indent = " ".repeat(prefix_width);

    wrapped
        .into_iter()
        .enumerate()
        .map(|(line_idx, segment)| {
            let head = if line_idx == 0 { &prefix } else { &indent };
            let head_styled = paint_rgb(head, C_MUTED, false);
            let body_styled = match style {
                ItemStyle::Normal => paint_rgb(&segment, C_WHITE, false),
                ItemStyle::Error => paint_rgb(&segment, C_RED, false),
                ItemStyle::Rainbow => rainbow_blink(&segment, now_ms),
            };
            format!("{head_styled}{body_styled}")
        })
        .collect()
}

fn note_item_lines(app: &App, width: usize, now_ms: i64) -> Vec<String> {
    if app.note_view == NoteView::Summary {
        let mut out = Vec::new();
        for (idx, point) in app.summary.iter().enumerate() {
            out.extend(numbered_lines(
                idx + 1,
                point,
                ItemStyle::Normal,
                width,
                now_ms,
            ));
        }
        if app.has_pending_notes() {
            let idx = out.len() + 1;
            out.extend(numbered_lines(
                idx,
                "AI 正在整理你的随记…",
                ItemStyle::Rainbow,
                width,
                now_ms,
            ));
        }
        if app.has_failed_notes() {
            let idx = out.len() + 1;
            out.extend(numbered_lines(
                idx,
                &format!("有 {} 条随记提炼失败（按 R 重试）", app.failed_note_count()),
                ItemStyle::Error,
                width,
                now_ms,
            ));
        }
        if out.is_empty() {
            return vec![paint_rgb(
                "  暂无随记，专注时按 N 随时记录灵感",
                C_MUTED,
                false,
            )];
        }
        return out;
    }

    if app.notes.is_empty() {
        return vec![paint_rgb("  暂无原始随记", C_MUTED, false)];
    }
    let mut out = Vec::new();
    for note in &app.notes {
        out.extend(numbered_lines(
            note.seq as usize,
            &note.text,
            ItemStyle::Normal,
            width,
            now_ms,
        ));
    }
    out
}

struct NoteLayout {
    header: String,
    items: Vec<String>,
    max_scroll: usize,
}

fn note_layout(app: &App, width: usize, height: usize, now_ms: i64) -> Option<NoteLayout> {
    if !app.is_break() || app.is_note_input() {
        return None;
    }
    let (sum_tab, raw_tab) = match app.note_view {
        NoteView::Summary => (
            paint_rgb(" ✨ AI 提炼 ", C_BREAK_A, true),
            paint_rgb(" 📝 原始随记 ", C_MUTED, false),
        ),
        NoteView::Original => (
            paint_rgb(" ✨ AI 提炼 ", C_MUTED, false),
            paint_rgb(" 📝 原始随记 ", C_BREAK_B, true),
        ),
    };
    let header_plain = " ✨ AI 提炼  |  📝 原始随记   ←→ 切换";
    let header_styled = format!(
        "{sum_tab}{DIM}│{RESET}{raw_tab}  {}",
        paint_rgb("←→ 切换", C_MUTED, false)
    );
    let content_w = dashboard_width(width);
    let header = fit_plain_styled(header_plain, &header_styled, content_w);
    let items = note_item_lines(app, content_w, now_ms);
    // 卡片 5 行 + 可能的提示横幅 + 可能的告警 + 列表标题 + 底部快捷键提示
    let reserved = 7 + usize::from(app.banner.is_some()) + usize::from(app.warn.is_some());
    let available = height.saturating_sub(reserved).max(1);
    let max_scroll = items.len().saturating_sub(available);
    Some(NoteLayout {
        header,
        items,
        max_scroll,
    })
}

pub fn max_note_scroll(app: &App, width: usize, height: usize) -> usize {
    note_layout(app, width, height, 0)
        .map(|l| l.max_scroll)
        .unwrap_or(0)
}

fn hint_line(app: &App, max_scroll: usize, width: usize) -> String {
    let mut parts = vec![
        if app.is_paused() {
            "Space 继续"
        } else {
            "Space 暂停"
        },
        "N 记一笔",
        "S 统计与随记",
    ];
    if app.is_break() {
        parts.push("←→ 切换视图");
        if max_scroll > 0 {
            parts.push("↑↓ 滚动");
        }
        if app.has_failed_notes() {
            parts.push("R 重试 AI");
        }
    }
    parts.push("Q 结束");
    let plain = format!(" {}", parts.join("  ·  "));
    fit_plain_styled(
        &plain,
        &paint_rgb(&plain, C_MUTED, false),
        width.saturating_sub(1),
    )
}

fn note_input_line(text: &str, cursor: usize, width: usize) -> String {
    let prefix = " ✎ 随记 › ";
    let hint = "  (Enter 保存 / Esc 取消)";
    let prefix_w = width_of(prefix);
    // 宽度不足时省略末尾提示，避免整行超过终端宽度、触发换行并把后续重绘顶下去。
    let hint = if width > prefix_w + width_of(hint) + 16 {
        hint
    } else {
        ""
    };
    let hint_w = width_of(hint);
    // 留出 2 列余量：整行恰好铺满时，部分终端的延迟换行会吃掉最后一个字符。
    let avail = width.saturating_sub(prefix_w + hint_w + 2).max(1);
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());

    let mut start = 0;
    loop {
        let slice: String = chars[start..cursor].iter().collect();
        if width_of(&slice) < avail || start >= cursor {
            break;
        }
        start += 1;
    }

    let mut visible = String::new();
    let mut used = 0;
    for &ch in &chars[start..] {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw > avail {
            break;
        }
        visible.push(ch);
        used += cw;
    }

    let cursor_in_visible = cursor.saturating_sub(start).min(visible.chars().count());
    let before: String = visible.chars().take(cursor_in_visible).collect();
    let after: String = visible.chars().skip(cursor_in_visible).collect();
    format!(
        "{}{}{}{}{}",
        paint_rgb(prefix, C_FOCUS_B, true),
        paint_rgb(&before, C_WHITE, false),
        paint_rgb("▏", C_FOCUS_A, true),
        paint_rgb(&after, C_WHITE, false),
        paint_rgb(hint, C_MUTED, false),
    )
}

fn stats_line(app: &App, now: Instant, width: usize) -> String {
    let total_focus = fmt_duration(app.focus_secs);
    let pause_total = fmt_duration(app.displayed_paused_total(now));
    // 按段拼装，窄终端下去掉放不下的整段，而不是把内容截成半个词。
    let segments = [
        (
            format!(" 🍅 {} 轮", app.focus_completed),
            format!(
                " {} {} {}",
                paint_rgb("🍅", C_FOCUS_A, false),
                paint_rgb(app.focus_completed, C_WHITE, true),
                paint_rgb("轮", C_MUTED, false)
            ),
        ),
        (
            format!("  ·  累计专注 {total_focus}"),
            format!(
                "  ·  {} {}",
                paint_rgb("累计专注", C_MUTED, false),
                paint_rgb(&total_focus, C_GREEN, true)
            ),
        ),
        (
            format!("  ·  暂停 {} 次 ({})", app.pause_count, pause_total),
            format!(
                "  ·  {} {} 次 ({})",
                paint_rgb("暂停", C_MUTED, false),
                paint_rgb(app.pause_count, C_WHITE, false),
                paint_rgb(&pause_total, C_MUTED, false)
            ),
        ),
    ];

    let mut plain = String::new();
    let mut styled = String::new();
    for (index, (piece_plain, piece_styled)) in segments.into_iter().enumerate() {
        if index > 0 && width_of(&plain) + width_of(&piece_plain) > width {
            break;
        }
        plain.push_str(&piece_plain);
        styled.push_str(&piece_styled);
    }

    if let Some(ind) = app.pause_indicator(now) {
        let anim_plain = format!(" +{}", fmt_duration(ind.remaining));
        if width_of(&plain) + width_of(&anim_plain) <= width {
            let anim_styled = if ind.faded {
                format!("{DIM}{}{RESET}", paint_rgb(&anim_plain, C_MUTED, false))
            } else {
                paint_rgb(&anim_plain, C_PAUSE_A, true)
            };
            plain.push_str(&anim_plain);
            styled.push_str(&anim_styled);
        }
    }
    fit_plain_styled(&plain, &styled, width)
}

pub fn dashboard_lines(app: &App, now: Instant, width: usize, height: usize) -> Vec<String> {
    let now_ms = now_millis();
    let (_, c2, accent) = theme_colors(app, now_ms);
    let orb = pulse_orb(now_ms, app.is_paused());

    let (phase_icon, phase_name, mood_text) = if app.is_paused() {
        ("", "已暂停", "深呼吸，准备好了随时按 Space 继续")
    } else {
        match app.phase.kind {
            PhaseKind::Focus => (ICON_FOCUS, "深度专注", "心无旁骛，沉浸在当下这一刻"),
            PhaseKind::ShortBreak => (ICON_SHORT_BREAK, "轻盈小憩", "离开屏幕远眺一下，喝口水吧"),
            PhaseKind::LongBreak => (
                ICON_LONG_BREAK,
                "悠长放松",
                "太棒了！你刚完成了一整组专注循环",
            ),
        }
    };

    let clock = Local::now().format("%H:%M:%S").to_string();
    let title_plain = if phase_icon.is_empty() {
        format!(" {orb} {phase_name} ")
    } else {
        format!(" {orb} {phase_icon} {phase_name} ")
    };
    let title_styled = if phase_icon.is_empty() {
        format!(
            " {} {} ",
            paint_rgb(orb, c2, true),
            paint_rgb(phase_name, accent, true)
        )
    } else {
        format!(
            " {} {} {} ",
            paint_rgb(orb, c2, true),
            phase_icon,
            paint_rgb(phase_name, accent, true)
        )
    };

    let content_w = dashboard_width(width);
    let card_w = content_w;
    let mut lines = Vec::new();
    lines.push(box_top(&title_plain, &title_styled, card_w, accent));

    let sub_left = format!(" {mood_text}");
    let sub_right = format!("🕒 {clock} ");
    let sub_plain = fit_segments(
        &sub_left,
        &sub_left,
        &sub_right,
        &sub_right,
        card_w.saturating_sub(4),
    );
    let sub_styled = fit_segments(
        &sub_left,
        &paint_rgb(&sub_left, C_MUTED, false),
        &sub_right,
        &paint_rgb(&sub_right, C_CYAN, false),
        card_w.saturating_sub(4),
    );
    lines.push(box_row(&sub_plain, &sub_styled, card_w, accent));

    let prog = progress_line(app, now, card_w.saturating_sub(4));
    let prog_plain = format!(" {:>3}% ", app.percent(now).round() as u64);
    lines.push(box_row(&prog_plain, &prog, card_w, accent));

    let stats = stats_line(app, now, card_w.saturating_sub(4));
    let stats_plain = format!(" 🍅 {} 轮", app.focus_completed);
    lines.push(box_row(&stats_plain, &stats, card_w, accent));

    lines.push(box_bottom(card_w, accent));

    if let Some(banner) = app.banner_text(now) {
        let plain = format!(" {banner}");
        lines.push(fit_plain_styled(
            &plain,
            &paint_rgb(&plain, C_GREEN, true),
            content_w,
        ));
    }

    if let Some(warn) = &app.warn {
        lines.push(fit_plain_styled(
            &format!(" ⚠ {warn}"),
            &paint_rgb(format!(" ⚠ {warn}"), C_RED, false),
            content_w,
        ));
    }

    if let (Some(text), Some(cursor)) = (app.input_text(), app.input_cursor()) {
        lines.push(String::new());
        lines.push(note_input_line(text, cursor, content_w));
    } else if let Some(layout) = note_layout(app, width, height, now_ms) {
        lines.push(layout.header);
        let available = height.saturating_sub(lines.len() + 1).max(1);
        let start = app.note_scroll.min(layout.max_scroll);
        for item in layout.items.iter().skip(start).take(available) {
            lines.push(item.clone());
        }
        lines.push(hint_line(app, layout.max_scroll, content_w));
    } else {
        lines.push(hint_line(app, 0, content_w));
    }

    let left_pad = width.saturating_sub(content_w) / 2;
    let pad = " ".repeat(left_pad);
    let padded: Vec<String> = lines
        .into_iter()
        .map(|line| format!("{pad}{line}"))
        .collect();
    // 横幅和告警是临时行：居中时不计入高度，避免它们出现或消失时整块界面上下跳动。
    let transient = usize::from(app.banner_text(now).is_some()) + usize::from(app.warn.is_some());
    let base_len = padded.len().saturating_sub(transient);
    let ideal_top = height.saturating_sub(base_len) / 2;
    let max_top = height.saturating_sub(padded.len());
    let top = ideal_top.min(max_top);
    let mut out = vec![String::new(); top];
    out.extend(padded);
    out
}

pub fn summary_lines(app: &App) -> Vec<String> {
    let now_ms = now_millis();
    let b = breath_factor(now_ms, 2800.0);
    let accent = C_BREAK_A.lerp(C_BREAK_B, b);
    let card_w = 48;

    let total_focus = fmt_duration(app.focus_secs);
    let pause_total = fmt_duration(app.displayed_paused_total(Instant::now()));
    let today = app.state.today();
    let today_focus = fmt_duration(std::time::Duration::from_secs(today.focus_secs));

    let title_plain = " 🍅 今日专注成绩单 · 辛苦啦 ";
    let title_styled = format!(
        " {} ",
        paint_rgb("🍅 今日专注成绩单 · 辛苦啦", accent, true)
    );

    let mut lines = Vec::new();
    lines.push(box_top(title_plain, &title_styled, card_w, accent));
    lines.push(box_row("", "", card_w, accent));

    let r1_plain = format!(
        " 本次完成：{} 轮  ·  专注 {}",
        app.focus_completed, total_focus
    );
    let r1_styled = format!(
        " 本次完成：{} 轮  ·  专注 {}",
        paint_rgb(app.focus_completed, C_FOCUS_B, true),
        paint_rgb(&total_focus, C_GREEN, true)
    );
    lines.push(box_row(&r1_plain, &r1_styled, card_w, accent));

    let r2_plain = format!(" 本次暂停：{} 次（共 {}）", app.pause_count, pause_total);
    let r2_styled = format!(
        " 本次暂停：{} 次（共 {}）",
        paint_rgb(app.pause_count, C_WHITE, false),
        paint_rgb(&pause_total, C_MUTED, false)
    );
    lines.push(box_row(&r2_plain, &r2_styled, card_w, accent));

    let r3_plain = format!(
        " 今日累计：{} 轮  ·  专注 {}",
        today.focus_completed, today_focus
    );
    let r3_styled = format!(
        " 今日累计：{} 轮  ·  专注 {}",
        paint_rgb(today.focus_completed, C_BREAK_A, true),
        paint_rgb(&today_focus, C_CYAN, true)
    );
    lines.push(box_row(&r3_plain, &r3_styled, card_w, accent));

    lines.push(box_row("", "", card_w, accent));
    lines.push(box_bottom(card_w, accent));
    lines
}

/// 二级页面：历史待办与专注统计（运行中按 S 打开）。
pub fn stats_page_lines(app: &App, width: usize, height: usize) -> Vec<String> {
    let now_ms = now_millis();
    let b = breath_factor(now_ms, 2800.0);
    let accent = C_LONG_A.lerp(C_LONG_B, b);
    let content_w = dashboard_width(width);
    let today = app.state.today();
    let total = app.state.totals();
    let today_focus = fmt_duration(std::time::Duration::from_secs(today.focus_secs));
    let total_focus = fmt_duration(std::time::Duration::from_secs(total.focus_secs));

    let title_plain = " 📊 统计与随记总览 ";
    let title_styled = format!(" {} ", paint_rgb("📊 统计与随记总览", accent, true));

    let mut lines = Vec::new();
    lines.push(box_top(title_plain, &title_styled, content_w, accent));
    let r1_plain = format!(
        " 今日：{} 轮  ·  专注 {today_focus}  ·  暂停 {} 次",
        today.focus_completed, today.pause_count
    );
    let r1_styled = format!(
        " 今日：{} 轮  ·  专注 {}  ·  暂停 {} 次",
        paint_rgb(today.focus_completed, C_FOCUS_B, true),
        paint_rgb(&today_focus, C_GREEN, true),
        paint_rgb(today.pause_count, C_WHITE, false),
    );
    lines.push(box_row(&r1_plain, &r1_styled, content_w, accent));

    let r2_plain = format!(
        " 累计：{} 轮  ·  专注 {total_focus}  ·  暂停 {} 次",
        total.focus_completed, total.pause_count
    );
    let r2_styled = format!(
        " 累计：{} 轮  ·  专注 {}  ·  暂停 {} 次",
        paint_rgb(total.focus_completed, C_LONG_A, true),
        paint_rgb(&total_focus, C_CYAN, true),
        paint_rgb(total.pause_count, C_WHITE, false),
    );
    lines.push(box_row(&r2_plain, &r2_styled, content_w, accent));
    lines.push(box_bottom(content_w, accent));

    let items = note_item_lines(app, content_w, now_ms);
    let (sum_tab, raw_tab) = match app.note_view {
        NoteView::Summary => (
            paint_rgb(" ✨ AI 提炼 ", C_BREAK_A, true),
            paint_rgb(" 📝 原始随记 ", C_MUTED, false),
        ),
        NoteView::Original => (
            paint_rgb(" ✨ AI 提炼 ", C_MUTED, false),
            paint_rgb(" 📝 原始随记 ", C_BREAK_B, true),
        ),
    };
    let header_plain = " ✨ AI 提炼  |  📝 原始随记   ←→ 切换";
    let header_styled = format!(
        "{sum_tab}{DIM}│{RESET}{raw_tab}  {}",
        paint_rgb("←→ 切换", C_MUTED, false)
    );
    lines.push(fit_plain_styled(header_plain, &header_styled, content_w));

    let reserved = lines.len() + 1;
    let available = height.saturating_sub(reserved).max(1);
    let max_scroll = items.len().saturating_sub(available);
    let start = app.note_scroll.min(max_scroll);
    for item in items.iter().skip(start).take(available) {
        lines.push(item.clone());
    }

    let hint_plain = " ←→ 切换视图  ·  ↑↓ 滚动  ·  S / Esc 返回计时";
    lines.push(fit_plain_styled(
        hint_plain,
        &paint_rgb(hint_plain, C_MUTED, false),
        content_w,
    ));

    center_block(lines, width, height)
}

/// 退出复盘页：展示本次与今日统计，并支持切换查看 AI 提炼与原始随记。
pub fn review_lines(app: &App, width: usize, height: usize) -> Vec<String> {
    let now_ms = now_millis();
    let content_w = dashboard_width(width);
    let mut lines = summary_lines(app);

    let items = note_item_lines(app, content_w, now_ms);
    let (sum_tab, raw_tab) = match app.note_view {
        NoteView::Summary => (
            paint_rgb(" ✨ AI 提炼 ", C_BREAK_A, true),
            paint_rgb(" 📝 原始随记 ", C_MUTED, false),
        ),
        NoteView::Original => (
            paint_rgb(" ✨ AI 提炼 ", C_MUTED, false),
            paint_rgb(" 📝 原始随记 ", C_BREAK_B, true),
        ),
    };
    let header_plain = " ✨ AI 提炼  |  📝 原始随记   ←→ 切换";
    let header_styled = format!(
        "{sum_tab}{DIM}│{RESET}{raw_tab}  {}",
        paint_rgb("←→ 切换", C_MUTED, false)
    );
    lines.push(String::new());
    lines.push(fit_plain_styled(header_plain, &header_styled, content_w));

    let reserved = lines.len() + 1;
    let available = height.saturating_sub(reserved).max(1);
    let max_scroll = items.len().saturating_sub(available);
    let start = app.note_scroll.min(max_scroll);
    for item in items.iter().skip(start).take(available) {
        lines.push(item.clone());
    }

    let hint_plain = " ←→ 切换视图  ·  ↑↓ 滚动  ·  Q / Enter 确认退出";
    lines.push(fit_plain_styled(
        hint_plain,
        &paint_rgb(hint_plain, C_MUTED, false),
        content_w,
    ));

    center_block(lines, width, height)
}

pub fn max_secondary_scroll(
    app: &App,
    width: usize,
    height: usize,
    reserved_header: usize,
) -> usize {
    let content_w = dashboard_width(width);
    let items = note_item_lines(app, content_w, 0);
    let available = height.saturating_sub(reserved_header + 1).max(1);
    items.len().saturating_sub(available)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Settings;
    use crate::record::{JournalEvent, SessionSink};
    use std::time::Duration;

    struct DummySink;
    impl SessionSink for DummySink {
        fn write(&mut self, _: JournalEvent) -> io::Result<()> {
            Ok(())
        }
    }

    fn make_app(focus_min: u64, break_min: u64) -> App {
        App::new(
            Settings::from_minutes(focus_min, break_min),
            Box::new(DummySink),
            Instant::now(),
        )
    }

    fn plain(text: &str) -> String {
        let mut out = String::new();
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
            out.push(ch);
        }
        out
    }

    #[test]
    fn clip_respects_double_width_chars() {
        assert_eq!(clip("番茄时钟", 4), "番茄");
        assert_eq!(clip("番茄时钟", 5), "番茄");
    }

    #[test]
    fn width_ignores_ansi_styles() {
        let styled = paint_rgb("专注", C_FOCUS_A, true);
        assert_eq!(width_of(&styled), 4);
    }

    #[test]
    fn duration_formatting() {
        assert_eq!(fmt_duration(Duration::from_secs(65)), "01:05");
        assert_eq!(fmt_duration(Duration::from_secs(3661)), "1:01:01");
    }

    #[test]
    fn form_digits_and_commit() {
        let mut form = Form::new();
        handle_form_key(
            &mut form,
            KeyEvent::new(KeyCode::Char('4'), KeyModifiers::NONE),
        );
        handle_form_key(
            &mut form,
            KeyEvent::new(KeyCode::Char('5'), KeyModifiers::NONE),
        );
        let action = handle_form_key(&mut form, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(action, FormAction::Start);
        assert_eq!(form.focus_min, 45);
    }

    #[test]
    fn form_rejects_out_of_range() {
        let mut form = Form::new();
        handle_form_key(
            &mut form,
            KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE),
        );
        let action = handle_form_key(&mut form, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(action, FormAction::Continue);
        assert!(form.error.is_some());
    }

    #[test]
    fn form_nudges_and_switches_fields() {
        let mut form = Form::new();
        handle_form_key(&mut form, KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(form.focus_min, DEFAULT_FOCUS_MINUTES + 1);
        handle_form_key(&mut form, KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(form.selected, Field::Break);
        handle_form_key(&mut form, KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(form.break_min, DEFAULT_BREAK_MINUTES - 1);
    }

    #[test]
    fn dashboard_lines_fit_terminal_width() {
        let app = make_app(25, 5);
        let lines = dashboard_lines(&app, Instant::now(), 80, 24);
        assert!(!lines.is_empty());
        for line in lines {
            assert!(width_of(&line) <= 80, "line too wide: {line}");
        }
    }

    #[test]
    fn note_input_line_stays_within_width() {
        let long = "这是一个很长的输入内容，用来确认超出宽度时仍然能看到光标和末尾内容";
        let total = long.chars().count();
        for width in [30usize, 40, 60, 80, 120] {
            for cursor in [0, total / 2, total] {
                let line = note_input_line(long, cursor, width);
                assert!(
                    width_of(&line) < width,
                    "width {width} cursor {cursor}: {}",
                    plain(&line)
                );
                assert!(plain(&line).contains('▏'), "{}", plain(&line));
            }
        }
        assert!(plain(&note_input_line("abc", 3, 80)).contains("Enter 保存"));
        assert!(!plain(&note_input_line("abc", 3, 30)).contains("Enter 保存"));
    }

    #[test]
    fn phase_icons_are_double_width() {
        for icon in [ICON_FOCUS, ICON_SHORT_BREAK, ICON_LONG_BREAK] {
            assert_eq!(width_of(icon), 2, "标题图标应为 2 列宽: {icon}");
            assert!(!icon.contains('\u{fe0f}'), "不要用 VS16 变体: {icon}");
        }
    }

    #[test]
    fn card_rows_share_the_same_width() {
        let form = Form::new();
        for width in [40usize, 53, 54, 55, 72, 80, 120, 181] {
            let lines = form_lines(&form, width);
            let widths: Vec<usize> = lines.iter().map(|line| width_of(line)).collect();
            assert!(
                widths.windows(2).all(|w| w[0] == w[1]),
                "form {width}: {widths:?}"
            );
        }

        let app = make_app(25, 5);
        for width in [40usize, 53, 54, 55, 72, 80, 120, 181] {
            let lines = dashboard_lines(&app, Instant::now(), width, 24);
            let widths: Vec<usize> = lines
                .iter()
                .filter(|line| width_of(line) > 0)
                .take(5)
                .map(|line| width_of(line))
                .collect();
            assert!(
                widths.len() == 5 && widths.windows(2).all(|w| w[0] == w[1]),
                "dashboard {width}: {widths:?}"
            );
        }
    }

    #[test]
    fn all_screens_are_centered() {
        let form_base = form_lines(&Form::new(), 80);
        let form = center_vertically(form_base.clone(), 24);
        let top = form.iter().take_while(|line| width_of(line) == 0).count();
        assert_eq!(top, (24 - form_base.len()) / 2);

        let app = make_app(25, 5);
        let lines = dashboard_lines(&app, Instant::now(), 80, 24);
        let content: Vec<&String> = lines.iter().filter(|line| width_of(line) > 0).collect();
        let top = lines.iter().take_while(|line| width_of(line) == 0).count();
        assert_eq!(top, (24 - content.len()) / 2);
        let card_top = lines
            .iter()
            .find(|line| width_of(line) > 0)
            .expect("dashboard has content");
        assert_eq!(width_of(card_top), 4 + 72);
        assert!(plain(card_top).starts_with("    ╭"), "{}", plain(card_top));

        let summary = center_block(summary_lines(&app), 80, 24);
        let top = summary
            .iter()
            .take_while(|line| width_of(line) == 0)
            .count();
        let content = summary.iter().filter(|line| width_of(line) > 0).count();
        assert_eq!(top, (24 - content) / 2);
        let card_top = summary
            .iter()
            .find(|line| width_of(line) > 0)
            .expect("summary has content");
        assert_eq!(width_of(card_top), 16 + 48);
    }

    #[test]
    fn layouts_stay_within_narrow_terminals() {
        let form = Form::new();
        for width in 20..=100 {
            for line in form_lines(&form, width) {
                assert!(
                    width_of(&line) < width,
                    "form width {width}: {}",
                    plain(&line)
                );
            }
        }

        let mut app = make_app(25, 5);
        app.warn = Some("AI 未启用：这是一段很长的告警信息，用来测试窄终端下的截断行为".into());
        for width in 20..=100 {
            for height in [8usize, 24] {
                for line in dashboard_lines(&app, Instant::now(), width, height) {
                    assert!(
                        width_of(&line) < width,
                        "dashboard width {width}: {}",
                        plain(&line)
                    );
                }
            }
        }
    }

    #[test]
    fn summary_card_rows_are_aligned() {
        let app = make_app(25, 5);
        let lines = summary_lines(&app);
        let widths: Vec<usize> = lines
            .iter()
            .filter(|line| plain(line).starts_with('│') || plain(line).starts_with('╭'))
            .map(|line| width_of(line))
            .collect();
        assert!(widths.len() >= 5, "{widths:?}");
        assert!(widths.iter().all(|w| *w == widths[0]), "{widths:?}");
        assert!(
            lines
                .iter()
                .filter(|line| plain(line).starts_with('│'))
                .all(|line| plain(line).ends_with('│'))
        );
    }

    #[test]
    fn stats_line_shows_pause_countdown() {
        let t0 = Instant::now();
        let mut app = make_app(25, 5);
        app.toggle_pause(t0);
        let line = stats_line(&app, t0 + Duration::from_secs(65), 100);
        assert!(width_of(&line) <= 100);
        assert!(plain(&line).contains("+01:05"), "{}", plain(&line));

        app.toggle_pause(t0 + Duration::from_secs(65));
        let faded = stats_line(
            &app,
            t0 + Duration::from_secs(65) + Duration::from_millis(900),
            100,
        );
        assert!(plain(&faded).contains("+00:00"), "{}", plain(&faded));
        let gone = stats_line(
            &app,
            t0 + Duration::from_secs(65) + Duration::from_secs(2),
            100,
        );
        assert!(!plain(&gone).contains('+'), "{}", plain(&gone));
    }

    #[test]
    fn break_dashboard_fits_height_and_reaches_last_note() {
        let mut app = make_app(1, 5);
        let t0 = Instant::now();
        app.tick(t0 + Duration::from_secs(60));
        assert!(app.is_break());
        for i in 0..30 {
            app.notes.push(crate::app::Note {
                seq: i + 1,
                id: format!("n{i}"),
                text: format!("测试随记条目 {i}"),
                state: crate::app::NoteState::Done,
            });
        }
        app.note_view = NoteView::Original;
        let max_s = max_note_scroll(&app, 80, 24);
        app.note_scroll = max_s;
        let lines = dashboard_lines(&app, t0 + Duration::from_secs(61), 80, 24);
        assert!(lines.len() <= 24, "{}", lines.len());
        let joined = lines
            .iter()
            .map(|line| plain(line))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("测试随记条目 29"), "{joined}");
    }

    #[test]
    fn note_scroll_is_bounded_and_indicated() {
        let mut app = make_app(1, 5);
        let t0 = Instant::now();
        app.tick(t0 + Duration::from_secs(60));
        assert!(app.is_break());
        for i in 0..10 {
            app.notes.push(crate::app::Note {
                seq: i + 1,
                id: format!("n{i}"),
                text: format!("测试随记条目 {i}"),
                state: crate::app::NoteState::Done,
            });
        }
        app.note_view = NoteView::Original;
        let max_s = max_note_scroll(&app, 60, 14);
        assert!(max_s > 0);
    }

    #[test]
    fn break_shows_summary_and_original_views() {
        let mut app = make_app(1, 5);
        let t0 = Instant::now();
        app.tick(t0 + Duration::from_secs(60));
        app.notes.push(crate::app::Note {
            seq: 1,
            id: "n1".into(),
            text: "原始笔记".into(),
            state: crate::app::NoteState::Done,
        });
        app.note_view = NoteView::Original;
        let lines = dashboard_lines(&app, t0 + Duration::from_secs(61), 80, 24);
        let joined = lines.join("\n");
        assert!(joined.contains("原始笔记"));
    }
}
