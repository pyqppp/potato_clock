use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};

use crate::ai::Outcome;
use crate::record::{
    APP_VERSION, AppState, JournalEvent, NoteRecord, NoteStatus, NoteUpdate, PhaseKind, RecordType,
    SCHEMA_VERSION, SessionRecord, SessionSink, SettingsSnapshot, make_id, make_note_id,
    save_state,
};

pub const DEFAULT_FOCUS_MINUTES: u64 = 25;
pub const DEFAULT_BREAK_MINUTES: u64 = 5;
pub const MIN_MINUTES: u64 = 1;
pub const MAX_MINUTES: u64 = 180;
/// 每个循环内的专注次数，满 4 次后进入长休息。
pub const FOCUS_PER_CYCLE: u32 = 4;
/// 实际净专注时长不足该值的阶段不写入记录文件。
pub const MIN_RECORDED_FOCUS_SECS: u64 = 5 * 60;
pub const MAX_NOTE_CHARS: usize = 500;
/// 单次暂停达到该时长才计入暂停次数。
pub const PAUSE_COUNT_THRESHOLD: Duration = Duration::from_secs(30);
/// 暂停结束后黄色数字倒数的时长。
pub const PAUSE_ANIM_COUNTDOWN: Duration = Duration::from_millis(800);
/// 黄色数字到 00:00 后的淡出时长。
pub const PAUSE_ANIM_FADE: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy)]
pub struct Settings {
    pub focus: Duration,
    pub short_break: Duration,
    pub long_break: Duration,
    pub focus_per_cycle: u32,
}

impl Settings {
    pub fn from_minutes(focus_minutes: u64, break_minutes: u64) -> Self {
        let focus = Duration::from_secs(focus_minutes.clamp(MIN_MINUTES, MAX_MINUTES) * 60);
        let short_break = Duration::from_secs(break_minutes.clamp(MIN_MINUTES, MAX_MINUTES) * 60);
        Self {
            focus,
            short_break,
            long_break: focus + short_break,
            focus_per_cycle: FOCUS_PER_CYCLE,
        }
    }

    pub fn snapshot(self) -> SettingsSnapshot {
        SettingsSnapshot {
            focus_secs: self.focus.as_secs(),
            break_secs: self.short_break.as_secs(),
            long_break_secs: self.long_break.as_secs(),
            focus_per_cycle: self.focus_per_cycle,
        }
    }
}

#[derive(Debug)]
pub struct PhaseRun {
    pub kind: PhaseKind,
    pub planned: Duration,
    pub started_at: DateTime<Local>,
    pub started_instant: Instant,
    pub paused_total: Duration,
    pub pause_started: Option<Instant>,
    pub cycle: u32,
    pub focus_in_cycle: u32,
}

impl PhaseRun {
    fn start(
        kind: PhaseKind,
        planned: Duration,
        cycle: u32,
        focus_in_cycle: u32,
        now: Instant,
        local_now: DateTime<Local>,
    ) -> Self {
        Self {
            kind,
            planned,
            started_at: local_now,
            started_instant: now,
            paused_total: Duration::ZERO,
            pause_started: None,
            cycle,
            focus_in_cycle,
        }
    }

    pub fn is_paused(&self) -> bool {
        self.pause_started.is_some()
    }

    /// 净有效时长：扣除所有暂停，且不会超过计划时长。
    pub fn net_elapsed(&self, now: Instant) -> Duration {
        let mut paused = self.paused_total;
        if let Some(paused_at) = self.pause_started {
            paused += now.saturating_duration_since(paused_at);
        }
        now.saturating_duration_since(self.started_instant)
            .saturating_sub(paused)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteView {
    Summary,
    Original,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NoteState {
    Pending,
    Running,
    Done,
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct Note {
    pub id: String,
    pub seq: u32,
    pub text: String,
    pub state: NoteState,
}

#[derive(Debug)]
pub struct NoteInput {
    pub text: String,
    /// 光标所在的字符下标，0 表示第一个字符之前。
    pub cursor: usize,
    paused_by_input: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct PauseAnimation {
    pub total: Duration,
    pub started: Instant,
}

#[derive(Debug, Clone, Copy)]
pub struct PauseIndicator {
    pub remaining: Duration,
    pub faded: bool,
}

pub struct App {
    pub settings: Settings,
    pub phase: PhaseRun,
    pub cycle: u32,
    pub focus_completed: u32,
    pub break_completed: u32,
    pub focus_secs: Duration,
    pub break_secs: Duration,
    pub run_paused: Duration,
    pub pause_count: u32,
    pub pause_anim: Option<PauseAnimation>,
    pub quit: bool,
    pub banner: Option<(String, Instant)>,
    pending_transition: Option<PhaseKind>,
    pub warn: Option<String>,
    pub notes: Vec<Note>,
    /// AI 合并修订后的完整总结列表，休息阶段按它展示。
    pub summary: Vec<String>,
    pub note_view: NoteView,
    pub note_scroll: usize,
    pub show_stats: bool,
    pub state: AppState,
    state_dir: Option<PathBuf>,
    pub input: Option<NoteInput>,
    sink: Box<dyn SessionSink>,
}

impl App {
    #[cfg(test)]
    pub fn new(settings: Settings, sink: Box<dyn SessionSink>, now: Instant) -> Self {
        Self::with_state(settings, sink, AppState::default(), None, now)
    }

    pub fn with_state(
        settings: Settings,
        sink: Box<dyn SessionSink>,
        state: AppState,
        state_dir: Option<PathBuf>,
        now: Instant,
    ) -> Self {
        let initial_summary = state.summary.clone();
        let phase = PhaseRun::start(PhaseKind::Focus, settings.focus, 1, 1, now, Local::now());
        Self {
            settings,
            phase,
            cycle: 1,
            focus_completed: 0,
            break_completed: 0,
            focus_secs: Duration::ZERO,
            break_secs: Duration::ZERO,
            run_paused: Duration::ZERO,
            pause_count: 0,
            pause_anim: None,
            quit: false,
            banner: None,
            pending_transition: None,
            warn: None,
            notes: Vec::new(),
            summary: initial_summary,
            note_view: NoteView::Summary,
            note_scroll: 0,
            show_stats: false,
            state,
            state_dir,
            input: None,
            sink,
        }
    }

    fn persist_state(&mut self) {
        if let Some(dir) = &self.state_dir
            && let Err(err) = save_state(dir, &self.state)
        {
            self.warn = Some(format!("状态保存失败：{err}"));
        }
    }

    /// 推进时间。计时以 Instant 为准，调用方只需定期传入当前时刻。
    pub fn tick(&mut self, now: Instant) {
        if self.quit {
            return;
        }
        if let Some((_, until)) = &self.banner
            && now >= *until
        {
            self.banner = None;
        }
        if let Some(anim) = &self.pause_anim
            && now >= anim.started + PAUSE_ANIM_COUNTDOWN + PAUSE_ANIM_FADE
        {
            self.pause_anim = None;
        }
        if self.phase.is_paused() {
            return;
        }
        if self.phase.net_elapsed(now) >= self.phase.planned {
            self.finish_phase(now);
        }
    }

    pub fn toggle_pause(&mut self, now: Instant) {
        if let Some(paused_at) = self.phase.pause_started.take() {
            let delta = now.saturating_duration_since(paused_at);
            self.phase.paused_total += delta;
            self.run_paused += delta;
            if delta >= PAUSE_COUNT_THRESHOLD {
                self.pause_count += 1;
                self.state.record_pause_count(&AppState::today_key(), 1);
                self.persist_state();
            }
            if !delta.is_zero() {
                self.pause_anim = Some(PauseAnimation {
                    total: delta,
                    started: now,
                });
            }
        } else {
            self.phase.pause_started = Some(now);
            self.pause_anim = None;
        }
    }

    pub fn quit_now(&mut self, now: Instant) {
        if self.quit {
            return;
        }
        let live_pause = self
            .phase
            .pause_started
            .map_or(Duration::ZERO, |paused_at| {
                now.saturating_duration_since(paused_at)
            });
        let actual = self.phase.net_elapsed(now).min(self.phase.planned);
        self.write_record(now, false, "quit", actual);
        self.run_paused += live_pause;
        if live_pause >= PAUSE_COUNT_THRESHOLD {
            self.pause_count += 1;
            self.state.record_pause_count(&AppState::today_key(), 1);
        }
        self.persist_state();
        self.quit = true;
        self.banner = None;
        self.input = None;
    }

    pub fn is_paused(&self) -> bool {
        self.phase.is_paused()
    }

    pub fn is_break(&self) -> bool {
        !self.phase.kind.is_focus()
    }

    pub fn is_note_input(&self) -> bool {
        self.input.is_some()
    }

    pub fn elapsed_net(&self, now: Instant) -> Duration {
        self.phase.net_elapsed(now).min(self.phase.planned)
    }

    pub fn remaining(&self, now: Instant) -> Duration {
        self.phase
            .planned
            .saturating_sub(self.phase.net_elapsed(now))
    }

    pub fn percent(&self, now: Instant) -> f64 {
        let planned = self.phase.planned.as_secs_f64();
        if planned <= 0.0 {
            return 100.0;
        }
        (self.phase.net_elapsed(now).as_secs_f64() / planned * 100.0).clamp(0.0, 100.0)
    }

    pub fn paused_total(&self, now: Instant) -> Duration {
        let mut paused = self.phase.paused_total;
        if let Some(paused_at) = self.phase.pause_started {
            paused += now.saturating_duration_since(paused_at);
        }
        paused
    }

    /// 展示用的累计暂停：暂停结束后做黄色数字倒数和数字增加的过渡。
    pub fn displayed_paused_total(&self, now: Instant) -> Duration {
        if let Some(anim) = &self.pause_anim {
            let elapsed = now.saturating_duration_since(anim.started);
            if elapsed < PAUSE_ANIM_COUNTDOWN {
                let progress = elapsed.as_secs_f64() / PAUSE_ANIM_COUNTDOWN.as_secs_f64();
                let remaining =
                    Duration::from_secs_f64(anim.total.as_secs_f64() * (1.0 - progress));
                return self.run_paused.saturating_sub(remaining);
            }
        }
        self.run_paused
    }

    /// 暂停中的黄色实时计时，以及暂停结束后倒计时到 00:00 的淡出阶段。
    pub fn pause_indicator(&self, now: Instant) -> Option<PauseIndicator> {
        if let Some(paused_at) = self.phase.pause_started {
            return Some(PauseIndicator {
                remaining: now.saturating_duration_since(paused_at),
                faded: false,
            });
        }
        let anim = self.pause_anim.as_ref()?;
        let elapsed = now.saturating_duration_since(anim.started);
        if elapsed < PAUSE_ANIM_COUNTDOWN {
            let progress = elapsed.as_secs_f64() / PAUSE_ANIM_COUNTDOWN.as_secs_f64();
            let remaining = Duration::from_secs_f64(anim.total.as_secs_f64() * (1.0 - progress));
            return Some(PauseIndicator {
                remaining,
                faded: false,
            });
        }
        if elapsed < PAUSE_ANIM_COUNTDOWN + PAUSE_ANIM_FADE {
            return Some(PauseIndicator {
                remaining: Duration::ZERO,
                faded: true,
            });
        }
        None
    }

    pub fn banner_text(&self, now: Instant) -> Option<&str> {
        self.banner
            .as_ref()
            .filter(|(_, until)| now < *until)
            .map(|(text, _)| text.as_str())
    }

    /// 按 n 打开记录输入；若计时正在走，先自动暂停。
    pub fn begin_note_input(&mut self, now: Instant) {
        if self.input.is_some() || self.quit {
            return;
        }
        let was_paused = self.phase.is_paused();
        if !was_paused {
            self.toggle_pause(now);
        }
        self.input = Some(NoteInput {
            text: String::new(),
            cursor: 0,
            paused_by_input: !was_paused,
        });
    }

    pub fn input_push_char(&mut self, ch: char) {
        if let Some(input) = &mut self.input {
            if input.text.chars().count() >= MAX_NOTE_CHARS {
                return;
            }
            let index = byte_index(&input.text, input.cursor);
            input.text.insert(index, ch);
            input.cursor += 1;
        }
    }

    pub fn input_backspace(&mut self) {
        if let Some(input) = &mut self.input
            && input.cursor > 0
        {
            let start = byte_index(&input.text, input.cursor - 1);
            let end = byte_index(&input.text, input.cursor);
            input.text.replace_range(start..end, "");
            input.cursor -= 1;
        }
    }

    pub fn input_delete(&mut self) {
        if let Some(input) = &mut self.input {
            let len = input.text.chars().count();
            if input.cursor < len {
                let start = byte_index(&input.text, input.cursor);
                let end = byte_index(&input.text, input.cursor + 1);
                input.text.replace_range(start..end, "");
            }
        }
    }

    pub fn input_left(&mut self) {
        if let Some(input) = &mut self.input {
            input.cursor = input.cursor.saturating_sub(1);
        }
    }

    pub fn input_right(&mut self) {
        if let Some(input) = &mut self.input
            && input.cursor < input.text.chars().count()
        {
            input.cursor += 1;
        }
    }

    pub fn input_home(&mut self) {
        if let Some(input) = &mut self.input {
            input.cursor = 0;
        }
    }

    pub fn input_end(&mut self) {
        if let Some(input) = &mut self.input {
            input.cursor = input.text.chars().count();
        }
    }

    pub fn input_text(&self) -> Option<&str> {
        self.input.as_ref().map(|input| input.text.as_str())
    }

    pub fn input_cursor(&self) -> Option<usize> {
        self.input.as_ref().map(|input| input.cursor)
    }

    /// 取消输入。若暂停是由本次输入触发的，则自动恢复计时。
    pub fn cancel_note_input(&mut self, now: Instant) {
        if let Some(input) = self.input.take()
            && input.paused_by_input
        {
            self.toggle_pause(now);
        }
    }

    /// 提交输入，返回 (记录 id, 原文)；空内容视为取消。
    pub fn submit_note_input(&mut self, now: Instant) -> Option<(String, String)> {
        let input = self.input.take()?;
        if input.paused_by_input {
            self.toggle_pause(now);
        }
        let text = input.text.trim().to_string();
        if text.is_empty() {
            return None;
        }

        let seq = self.notes.len() as u32 + 1;
        let created_at = Local::now();
        let id = make_note_id(&created_at, seq);
        let note = Note {
            id: id.clone(),
            seq,
            text: text.clone(),
            state: NoteState::Pending,
        };
        self.notes.push(note);
        self.note_scroll = 0;

        let record = NoteRecord {
            schema: SCHEMA_VERSION,
            record_type: RecordType::Note,
            id: id.clone(),
            seq,
            text: text.clone(),
            created_at,
            kind: self.phase.kind,
            cycle: self.cycle,
            focus_in_cycle: self.phase.focus_in_cycle,
            phase_id: make_id(&self.phase.started_at),
            status: NoteStatus::Pending,
            app_version: APP_VERSION.to_string(),
        };
        if let Err(err) = self.sink.write(JournalEvent::Note(record)) {
            self.warn = Some(format!("记录写入失败：{err}"));
        }

        Some((id, text))
    }

    pub fn mark_note_running(&mut self, id: &str) {
        if let Some(note) = self.notes.iter_mut().find(|note| note.id == id) {
            note.state = NoteState::Running;
        }
    }

    pub fn apply_note_outcome(&mut self, outcome: Outcome) {
        let (status, points, error) = match &outcome.result {
            Ok(points) => {
                self.summary = points.clone();
                self.state.set_summary(points.clone());
                self.persist_state();
                (NoteStatus::Done, points.clone(), None)
            }
            Err(err) => (NoteStatus::Failed, Vec::new(), Some(err.clone())),
        };

        for id in &outcome.note_ids {
            if let Some(note) = self.notes.iter_mut().find(|note| note.id == *id) {
                let new_state = match status {
                    NoteStatus::Done => NoteState::Done,
                    NoteStatus::Failed => NoteState::Failed(error.clone().unwrap_or_default()),
                    _ => note.state.clone(),
                };
                note.state = new_state;
            }
        }

        for id in outcome.note_ids {
            let update = NoteUpdate {
                schema: SCHEMA_VERSION,
                record_type: RecordType::NoteUpdate,
                id,
                status,
                points: points.clone(),
                error: error.clone(),
                model: outcome.model.clone(),
                reasoning_effort: outcome.reasoning_effort.clone(),
                updated_at: Local::now(),
            };
            if let Err(err) = self.sink.write(JournalEvent::NoteUpdate(update)) {
                self.warn = Some(format!("记录写入失败：{err}"));
            }
        }
    }

    pub fn has_failed_notes(&self) -> bool {
        self.notes
            .iter()
            .any(|note| matches!(note.state, NoteState::Failed(_)))
    }

    pub fn failed_note_count(&self) -> usize {
        self.notes
            .iter()
            .filter(|note| matches!(note.state, NoteState::Failed(_)))
            .count()
    }

    pub fn has_pending_notes(&self) -> bool {
        self.notes
            .iter()
            .any(|note| matches!(note.state, NoteState::Pending | NoteState::Running))
    }

    /// 把所有失败项合并成一次重试；返回 (id 列表, 合并后的原文)。
    pub fn retry_failed_notes(&mut self) -> Option<(Vec<String>, String)> {
        let failed: Vec<(String, String)> = self
            .notes
            .iter()
            .filter(|note| matches!(note.state, NoteState::Failed(_)))
            .map(|note| (note.id.clone(), note.text.clone()))
            .collect();
        if failed.is_empty() {
            return None;
        }
        for note in &mut self.notes {
            if matches!(note.state, NoteState::Failed(_)) {
                note.state = NoteState::Running;
            }
        }
        self.note_scroll = 0;
        let ids = failed.iter().map(|(id, _)| id.clone()).collect();
        let text = failed
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        Some((ids, text))
    }

    pub fn toggle_stats(&mut self) {
        self.show_stats = !self.show_stats;
        self.note_scroll = 0;
    }

    pub fn toggle_note_view(&mut self) {
        self.note_view = match self.note_view {
            NoteView::Summary => NoteView::Original,
            NoteView::Original => NoteView::Summary,
        };
        self.note_scroll = 0;
    }

    pub fn scroll_notes(&mut self, up: bool, max_scroll: usize) {
        if up {
            self.note_scroll = (self.note_scroll + 1).min(max_scroll);
        } else {
            self.note_scroll = self.note_scroll.saturating_sub(1);
        }
    }

    fn finish_phase(&mut self, now: Instant) {
        let finished = self.phase.kind;
        let planned = self.phase.planned;
        self.write_record(now, true, "finished", planned);

        let (next_kind, next_planned, next_cycle, next_focus_index, banner) = match finished {
            PhaseKind::Focus => {
                if self.phase.focus_in_cycle >= self.settings.focus_per_cycle {
                    (
                        PhaseKind::LongBreak,
                        self.settings.long_break,
                        self.cycle,
                        self.phase.focus_in_cycle,
                        format!(
                            "专注完成，进入长休息（{} 分钟）",
                            self.settings.long_break.as_secs() / 60
                        ),
                    )
                } else {
                    (
                        PhaseKind::ShortBreak,
                        self.settings.short_break,
                        self.cycle,
                        self.phase.focus_in_cycle,
                        format!(
                            "专注完成，进入短休息（{} 分钟）",
                            self.settings.short_break.as_secs() / 60
                        ),
                    )
                }
            }
            PhaseKind::ShortBreak => {
                let next_focus = (self.phase.focus_in_cycle + 1).min(self.settings.focus_per_cycle);
                (
                    PhaseKind::Focus,
                    self.settings.focus,
                    self.cycle,
                    next_focus,
                    format!("休息结束，开始第 {} 轮第 {} 次专注", self.cycle, next_focus),
                )
            }
            PhaseKind::LongBreak => {
                let next_cycle = self.cycle + 1;
                (
                    PhaseKind::Focus,
                    self.settings.focus,
                    next_cycle,
                    1,
                    format!("长休息结束，开始第 {} 轮专注", next_cycle),
                )
            }
        };

        self.cycle = next_cycle;
        self.phase = PhaseRun::start(
            next_kind,
            next_planned,
            next_cycle,
            next_focus_index,
            now,
            Local::now(),
        );
        self.note_scroll = 0;
        self.banner = Some((banner, now + Duration::from_millis(1200)));
        self.pending_transition = Some(next_kind);
    }

    /// 取走刚发生的阶段切换（供主循环播放切换动画和提示音）。
    pub fn take_phase_transition(&mut self) -> Option<PhaseKind> {
        self.pending_transition.take()
    }

    /// 切换动画播放完后重新计时顶部横幅的显示时间。
    pub fn hold_banner(&mut self, now: Instant) {
        if let Some((_, until)) = &mut self.banner {
            *until = now + Duration::from_millis(1200);
        }
    }

    fn write_record(&mut self, now: Instant, completed: bool, end_reason: &str, actual: Duration) {
        let paused = self.paused_total(now);
        let phase = &self.phase;
        let record = SessionRecord {
            schema: SCHEMA_VERSION,
            record_type: RecordType::Phase,
            id: make_id(&phase.started_at),
            kind: phase.kind,
            cycle: phase.cycle,
            focus_in_cycle: phase.focus_in_cycle,
            started_at: phase.started_at,
            ended_at: Local::now(),
            planned_secs: phase.planned.as_secs(),
            actual_secs: actual.as_secs(),
            paused_secs: paused.as_secs(),
            completed,
            end_reason: end_reason.to_string(),
            settings: self.settings.snapshot(),
            app_version: APP_VERSION.to_string(),
        };

        let kind = phase.kind;
        let should_persist = !(kind.is_focus() && actual.as_secs() < MIN_RECORDED_FOCUS_SECS);
        if should_persist {
            self.state.record_phase(&record);
            if let Err(err) = self.sink.write(JournalEvent::Phase(record)) {
                self.warn = Some(format!("记录写入失败：{err}"));
            }
            self.persist_state();
        }

        if kind.is_focus() {
            self.focus_secs += actual;
            if completed {
                self.focus_completed += 1;
            }
        } else {
            self.break_secs += actual;
            if completed {
                self.break_completed += 1;
            }
        }
    }
}

fn byte_index(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(index, _)| index)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[derive(Clone, Default)]
    struct SharedSink(Rc<RefCell<Vec<JournalEvent>>>);

    impl SharedSink {
        fn phases(&self) -> Vec<SessionRecord> {
            self.0
                .borrow()
                .iter()
                .filter_map(|event| match event {
                    JournalEvent::Phase(record) => Some(record.clone()),
                    _ => None,
                })
                .collect()
        }

        fn notes(&self) -> Vec<NoteRecord> {
            self.0
                .borrow()
                .iter()
                .filter_map(|event| match event {
                    JournalEvent::Note(record) => Some(record.clone()),
                    _ => None,
                })
                .collect()
        }

        fn updates(&self) -> Vec<NoteUpdate> {
            self.0
                .borrow()
                .iter()
                .filter_map(|event| match event {
                    JournalEvent::NoteUpdate(record) => Some(record.clone()),
                    _ => None,
                })
                .collect()
        }
    }

    impl SessionSink for SharedSink {
        fn write(&mut self, event: JournalEvent) -> std::io::Result<()> {
            self.0.borrow_mut().push(event);
            Ok(())
        }
    }

    fn setup() -> (App, SharedSink, Instant) {
        let sink = SharedSink::default();
        let t0 = Instant::now();
        let app = App::new(
            Settings::from_minutes(DEFAULT_FOCUS_MINUTES, DEFAULT_BREAK_MINUTES),
            Box::new(sink.clone()),
            t0,
        );
        (app, sink, t0)
    }

    fn advance(app: &mut App, now: &mut Instant, secs: u64) {
        *now += Duration::from_secs(secs);
        app.tick(*now);
    }

    fn outcome(ids: &[&str], points: &[&str]) -> Outcome {
        Outcome {
            note_ids: ids.iter().map(|id| id.to_string()).collect(),
            result: Ok(points.iter().map(|point| point.to_string()).collect()),
            model: "deepseek-flash".to_string(),
            reasoning_effort: "high".to_string(),
        }
    }

    fn failure(ids: &[&str], error: &str) -> Outcome {
        Outcome {
            note_ids: ids.iter().map(|id| id.to_string()).collect(),
            result: Err(error.to_string()),
            model: "deepseek-flash".to_string(),
            reasoning_effort: "high".to_string(),
        }
    }

    #[test]
    fn long_break_after_fourth_focus() {
        let (mut app, sink, t0) = setup();
        let settings = app.settings;
        let mut now = t0;

        assert_eq!(app.phase.kind, PhaseKind::Focus);
        assert_eq!(app.phase.focus_in_cycle, 1);

        for round in 1..=3 {
            advance(&mut app, &mut now, settings.focus.as_secs());
            assert_eq!(app.phase.kind, PhaseKind::ShortBreak, "round {round}");
            advance(&mut app, &mut now, settings.short_break.as_secs());
            assert_eq!(app.phase.kind, PhaseKind::Focus);
            assert_eq!(app.phase.focus_in_cycle, round + 1);
        }

        advance(&mut app, &mut now, settings.focus.as_secs());
        assert_eq!(app.phase.kind, PhaseKind::LongBreak);
        assert_eq!(app.phase.planned, settings.focus + settings.short_break);
        assert_eq!(app.phase.focus_in_cycle, 4);

        advance(&mut app, &mut now, settings.long_break.as_secs());
        assert_eq!(app.phase.kind, PhaseKind::Focus);
        assert_eq!(app.phase.focus_in_cycle, 1);
        assert_eq!(app.cycle, 2);

        let records = sink.phases();
        assert_eq!(records.len(), 8);
        assert!(records.iter().all(|r| r.completed));
        assert_eq!(
            records
                .iter()
                .filter(|r| r.kind == PhaseKind::Focus)
                .count(),
            4
        );
        assert_eq!(records.last().unwrap().kind, PhaseKind::LongBreak);
        assert_eq!(records.last().unwrap().focus_in_cycle, 4);
    }

    #[test]
    fn pause_freezes_elapsed_time() {
        let (mut app, _sink, t0) = setup();

        app.toggle_pause(t0 + Duration::from_secs(60));
        assert!(app.is_paused());
        assert_eq!(
            app.elapsed_net(t0 + Duration::from_secs(600)),
            Duration::from_secs(60)
        );

        app.toggle_pause(t0 + Duration::from_secs(900));
        assert!(!app.is_paused());
        assert_eq!(
            app.elapsed_net(t0 + Duration::from_secs(960)),
            Duration::from_secs(120)
        );

        app.tick(t0 + Duration::from_secs(2339));
        assert_eq!(app.phase.kind, PhaseKind::Focus);
        app.tick(t0 + Duration::from_secs(2340));
        assert_eq!(app.phase.kind, PhaseKind::ShortBreak);
    }

    #[test]
    fn phase_transition_is_reported_once() {
        let (mut app, _sink, t0) = setup();
        let focus = app.settings.focus.as_secs();
        assert_eq!(app.take_phase_transition(), None);
        app.tick(t0 + Duration::from_secs(focus));
        assert_eq!(app.take_phase_transition(), Some(PhaseKind::ShortBreak));
        assert_eq!(app.take_phase_transition(), None);
    }

    #[test]
    fn finish_boundary_is_exact() {
        let (mut app, _sink, t0) = setup();
        let focus = app.settings.focus.as_secs();

        app.tick(t0 + Duration::from_secs(focus - 1));
        assert_eq!(app.phase.kind, PhaseKind::Focus);
        app.tick(t0 + Duration::from_secs(focus));
        assert_eq!(app.phase.kind, PhaseKind::ShortBreak);
    }

    #[test]
    fn quit_records_incomplete_session() {
        let (mut app, sink, t0) = setup();
        app.toggle_pause(t0 + Duration::from_secs(300));
        app.toggle_pause(t0 + Duration::from_secs(360));
        app.quit_now(t0 + Duration::from_secs(400));

        assert!(app.quit);
        let records = sink.phases();
        assert_eq!(records.len(), 1);
        let record = &records[0];
        assert!(!record.completed);
        assert_eq!(record.end_reason, "quit");
        assert_eq!(record.actual_secs, 340);
        assert_eq!(record.paused_secs, 60);
        assert_eq!(record.kind, PhaseKind::Focus);
        assert_eq!(app.focus_completed, 0);
        assert_eq!(app.focus_secs, Duration::from_secs(340));
    }

    #[test]
    fn short_focus_is_not_persisted() {
        let (mut app, sink, t0) = setup();
        app.quit_now(t0 + Duration::from_secs(299));
        assert!(sink.phases().is_empty());
    }

    #[test]
    fn focus_at_threshold_is_persisted() {
        let (mut app, sink, t0) = setup();
        app.quit_now(t0 + Duration::from_secs(MIN_RECORDED_FOCUS_SECS));
        let records = sink.phases();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].actual_secs, MIN_RECORDED_FOCUS_SECS);
    }

    #[test]
    fn short_completed_focus_is_skipped_but_break_is_recorded() {
        let settings = Settings::from_minutes(4, 1);
        let sink = SharedSink::default();
        let t0 = Instant::now();
        let mut app = App::new(settings, Box::new(sink.clone()), t0);

        app.tick(t0 + Duration::from_secs(4 * 60));
        assert_eq!(app.phase.kind, PhaseKind::ShortBreak);
        assert!(sink.phases().is_empty());

        app.tick(t0 + Duration::from_secs(4 * 60 + 60));
        let records = sink.phases();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].kind, PhaseKind::ShortBreak);
    }

    #[test]
    fn pause_at_completion_waits_for_resume() {
        let (mut app, _sink, t0) = setup();
        app.toggle_pause(t0 + Duration::from_secs(1500));
        app.tick(t0 + Duration::from_secs(1600));
        assert_eq!(app.phase.kind, PhaseKind::Focus);
        app.toggle_pause(t0 + Duration::from_secs(1600));
        app.tick(t0 + Duration::from_secs(1601));
        assert_eq!(app.phase.kind, PhaseKind::ShortBreak);
    }

    #[test]
    fn percent_and_remaining_stay_within_bounds() {
        let (app, _sink, t0) = setup();
        assert_eq!(app.percent(t0), 0.0);
        assert_eq!(app.percent(t0 + Duration::from_secs(750)), 50.0);
        assert_eq!(
            app.remaining(t0 + Duration::from_secs(750)),
            Duration::from_secs(750)
        );
        assert_eq!(
            app.remaining(t0 + Duration::from_secs(5000)),
            Duration::ZERO
        );
        assert_eq!(app.percent(t0 + Duration::from_secs(5000)), 100.0);
    }

    #[test]
    fn long_break_equals_focus_plus_break() {
        let settings = Settings::from_minutes(25, 5);
        assert_eq!(settings.focus, Duration::from_secs(25 * 60));
        assert_eq!(settings.short_break, Duration::from_secs(5 * 60));
        assert_eq!(settings.long_break, Duration::from_secs(30 * 60));
        assert_eq!(settings.focus_per_cycle, 4);
    }

    #[test]
    fn note_input_pauses_and_resumes() {
        let (mut app, sink, t0) = setup();
        app.begin_note_input(t0 + Duration::from_secs(10));
        assert!(app.is_paused());
        assert!(app.is_note_input());

        app.input_push_char('写');
        app.input_push_char('周');
        app.input_push_char('报');
        let (id, text) = app.submit_note_input(t0 + Duration::from_secs(20)).unwrap();
        assert_eq!(text, "写周报");
        assert!(!app.is_paused());
        assert!(!app.is_note_input());
        assert_eq!(app.notes.len(), 1);
        assert_eq!(app.notes[0].seq, 1);
        assert_eq!(app.notes[0].id, id);

        let records = sink.notes();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].text, "写周报");
        assert_eq!(records[0].seq, 1);
        assert_eq!(app.notes[0].state, NoteState::Pending);
    }

    #[test]
    fn note_input_keeps_manual_pause() {
        let (mut app, _sink, t0) = setup();
        app.toggle_pause(t0 + Duration::from_secs(5));
        app.begin_note_input(t0 + Duration::from_secs(10));
        app.input_push_char('a');
        app.submit_note_input(t0 + Duration::from_secs(20));
        assert!(app.is_paused());
    }

    #[test]
    fn note_input_cancel_resumes() {
        let (mut app, _sink, t0) = setup();
        app.begin_note_input(t0);
        app.cancel_note_input(t0 + Duration::from_secs(5));
        assert!(!app.is_paused());
        assert!(app.notes.is_empty());
    }

    #[test]
    fn empty_note_is_discarded() {
        let (mut app, _sink, t0) = setup();
        app.begin_note_input(t0);
        app.input_push_char(' ');
        assert!(app.submit_note_input(t0).is_none());
        assert!(app.notes.is_empty());
        assert!(!app.is_paused());
    }

    #[test]
    fn input_cursor_moves_and_edits() {
        let (mut app, _sink, t0) = setup();
        app.begin_note_input(t0);
        for ch in "abc".chars() {
            app.input_push_char(ch);
        }
        assert_eq!(app.input_cursor(), Some(3));
        app.input_left();
        app.input_left();
        app.input_push_char('X');
        assert_eq!(app.input_text(), Some("aXbc"));
        assert_eq!(app.input_cursor(), Some(2));
        app.input_backspace();
        assert_eq!(app.input_text(), Some("abc"));
        assert_eq!(app.input_cursor(), Some(1));
        app.input_delete();
        assert_eq!(app.input_text(), Some("ac"));
        app.input_home();
        assert_eq!(app.input_cursor(), Some(0));
        app.input_end();
        assert_eq!(app.input_cursor(), Some(2));
    }

    #[test]
    fn note_outcome_replaces_global_summary() {
        let (mut app, sink, t0) = setup();
        app.begin_note_input(t0);
        app.input_push_char('a');
        let (first, _) = app.submit_note_input(t0).unwrap();
        app.apply_note_outcome(outcome(&[&first], &["待办：第一条"]));
        assert_eq!(app.summary, vec!["待办：第一条"]);
        assert_eq!(app.notes[0].state, NoteState::Done);

        app.begin_note_input(t0);
        app.input_push_char('b');
        let (second, _) = app.submit_note_input(t0).unwrap();
        app.apply_note_outcome(outcome(&[&second], &["待办：第一条", "待确认：第二条"]));
        assert_eq!(app.summary, vec!["待办：第一条", "待确认：第二条"]);
        assert_eq!(app.notes[1].state, NoteState::Done);
        assert_eq!(app.notes[0].state, NoteState::Done);

        let updates = sink.updates();
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[1].points, app.summary);
    }

    #[test]
    fn failed_notes_are_retried_together() {
        let (mut app, sink, t0) = setup();
        for ch in ['a', 'b'] {
            app.begin_note_input(t0);
            app.input_push_char(ch);
            app.submit_note_input(t0).unwrap();
        }
        let ids: Vec<String> = app.notes.iter().map(|note| note.id.clone()).collect();
        app.apply_note_outcome(failure(&[&ids[0]], "HTTP 500"));
        app.apply_note_outcome(failure(&[&ids[1]], "HTTP 500"));
        assert_eq!(app.failed_note_count(), 2);

        let (retry_ids, text) = app.retry_failed_notes().unwrap();
        assert_eq!(retry_ids, ids);
        assert_eq!(text, "a\nb");
        assert!(!app.has_failed_notes());
        assert!(app.has_pending_notes());

        app.apply_note_outcome(outcome(&[&ids[0], &ids[1]], &["待办：a", "待办：b"]));
        assert!(app.notes.iter().all(|note| note.state == NoteState::Done));
        assert_eq!(app.summary.len(), 2);
        assert_eq!(sink.updates().len(), 4);
    }

    #[test]
    fn pause_counts_only_at_thirty_seconds() {
        let (mut app, _sink, t0) = setup();
        app.toggle_pause(t0);
        app.toggle_pause(t0 + Duration::from_secs(29));
        assert_eq!(app.run_paused, Duration::from_secs(29));
        assert_eq!(app.pause_count, 0);

        app.toggle_pause(t0 + Duration::from_secs(100));
        app.toggle_pause(t0 + Duration::from_secs(130));
        assert_eq!(app.run_paused, Duration::from_secs(59));
        assert_eq!(app.pause_count, 1);
    }

    #[test]
    fn pause_indicator_animates_into_total() {
        let (mut app, _sink, t0) = setup();
        app.toggle_pause(t0);
        let during = app.pause_indicator(t0 + Duration::from_secs(40)).unwrap();
        assert_eq!(during.remaining, Duration::from_secs(40));
        assert!(!during.faded);
        app.toggle_pause(t0 + Duration::from_secs(40));

        assert_eq!(
            app.displayed_paused_total(t0 + Duration::from_secs(40)),
            Duration::ZERO
        );
        assert_eq!(
            app.displayed_paused_total(t0 + Duration::from_secs(40) + PAUSE_ANIM_COUNTDOWN),
            Duration::from_secs(40)
        );
        let mid = app
            .pause_indicator(t0 + Duration::from_secs(40) + PAUSE_ANIM_COUNTDOWN / 2)
            .unwrap();
        assert!(mid.remaining > Duration::ZERO && mid.remaining < Duration::from_secs(40));
        let faded = app
            .pause_indicator(t0 + Duration::from_secs(40) + PAUSE_ANIM_COUNTDOWN)
            .unwrap();
        assert!(faded.faded);
        assert_eq!(faded.remaining, Duration::ZERO);
    }

    #[test]
    fn note_input_pause_counts_when_long_enough() {
        let (mut app, _sink, t0) = setup();
        app.begin_note_input(t0);
        app.input_push_char('x');
        app.submit_note_input(t0 + Duration::from_secs(31));
        assert_eq!(app.run_paused, Duration::from_secs(31));
        assert_eq!(app.pause_count, 1);
    }

    #[test]
    fn pause_total_accumulates_across_phases() {
        let (mut app, _sink, t0) = setup();
        app.toggle_pause(t0);
        app.toggle_pause(t0 + Duration::from_secs(30));
        app.tick(t0 + Duration::from_secs(1530));
        assert_eq!(app.phase.kind, PhaseKind::ShortBreak);
        app.toggle_pause(t0 + Duration::from_secs(1531));
        app.toggle_pause(t0 + Duration::from_secs(1561));
        assert_eq!(app.run_paused, Duration::from_secs(60));
        assert_eq!(app.pause_count, 2);
    }

    #[test]
    fn note_view_toggles_and_scrolls() {
        let (mut app, _sink, t0) = setup();
        assert_eq!(app.note_view, NoteView::Summary);
        app.toggle_note_view();
        assert_eq!(app.note_view, NoteView::Original);
        app.note_scroll = 0;
        app.scroll_notes(true, 5);
        assert_eq!(app.note_scroll, 1);
        app.scroll_notes(true, 5);
        app.scroll_notes(true, 5);
        app.scroll_notes(true, 5);
        app.scroll_notes(true, 5);
        assert_eq!(app.note_scroll, 5);
        app.scroll_notes(false, 5);
        assert_eq!(app.note_scroll, 4);
        app.toggle_note_view();
        assert_eq!(app.note_view, NoteView::Summary);
        assert_eq!(app.note_scroll, 0);
        let _ = t0;
    }
}
