use std::time::{Duration, Instant};

use chrono::{DateTime, Local};

use crate::record::{
    APP_VERSION, PhaseKind, SCHEMA_VERSION, SessionRecord, SessionSink, SettingsSnapshot, make_id,
};

pub const DEFAULT_FOCUS_MINUTES: u64 = 25;
pub const DEFAULT_BREAK_MINUTES: u64 = 5;
pub const MIN_MINUTES: u64 = 1;
pub const MAX_MINUTES: u64 = 180;
/// 每个循环内的专注次数，满 4 次后进入长休息。
pub const FOCUS_PER_CYCLE: u32 = 4;
/// 实际净专注时长不足该值的阶段不写入记录文件。
pub const MIN_RECORDED_FOCUS_SECS: u64 = 5 * 60;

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

pub struct App {
    pub settings: Settings,
    pub phase: PhaseRun,
    pub cycle: u32,
    pub focus_completed: u32,
    pub break_completed: u32,
    pub focus_secs: Duration,
    pub break_secs: Duration,
    pub quit: bool,
    pub banner: Option<(String, Instant)>,
    pub warn: Option<String>,
    sink: Box<dyn SessionSink>,
}

impl App {
    pub fn new(settings: Settings, sink: Box<dyn SessionSink>, now: Instant) -> Self {
        let phase = PhaseRun::start(PhaseKind::Focus, settings.focus, 1, 1, now, Local::now());
        Self {
            settings,
            phase,
            cycle: 1,
            focus_completed: 0,
            break_completed: 0,
            focus_secs: Duration::ZERO,
            break_secs: Duration::ZERO,
            quit: false,
            banner: None,
            warn: None,
            sink,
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
        if self.phase.is_paused() {
            return;
        }
        if self.phase.net_elapsed(now) >= self.phase.planned {
            self.finish_phase(now);
        }
    }

    pub fn toggle_pause(&mut self, now: Instant) {
        if let Some(paused_at) = self.phase.pause_started.take() {
            self.phase.paused_total += now.saturating_duration_since(paused_at);
        } else {
            self.phase.pause_started = Some(now);
        }
    }

    pub fn quit_now(&mut self, now: Instant) {
        if self.quit {
            return;
        }
        let actual = self.phase.net_elapsed(now).min(self.phase.planned);
        self.write_record(now, false, "quit", actual);
        self.quit = true;
        self.banner = None;
    }

    pub fn is_paused(&self) -> bool {
        self.phase.is_paused()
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

    /// 按当前暂停状态推算的结束时刻。
    pub fn projected_end(&self, now: Instant) -> DateTime<Local> {
        let extra = self
            .phase
            .pause_started
            .map_or(Duration::ZERO, |paused_at| {
                now.saturating_duration_since(paused_at)
            });
        let total = self.phase.planned + self.phase.paused_total + extra;
        self.phase.started_at + chrono::Duration::seconds(total.as_secs() as i64)
    }

    pub fn banner_text(&self, now: Instant) -> Option<&str> {
        self.banner
            .as_ref()
            .filter(|(_, until)| now < *until)
            .map(|(text, _)| text.as_str())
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
        self.banner = Some((banner.clone(), now + Duration::from_millis(1200)));

        crate::term::beep();
        crate::term::notify("番茄钟", &banner);
    }

    fn write_record(&mut self, now: Instant, completed: bool, end_reason: &str, actual: Duration) {
        let paused = self.paused_total(now);
        let phase = &self.phase;
        let record = SessionRecord {
            schema: SCHEMA_VERSION,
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

        let should_persist = !(phase.kind.is_focus() && actual.as_secs() < MIN_RECORDED_FOCUS_SECS);
        if should_persist && let Err(err) = self.sink.write(&record) {
            self.warn = Some(format!("记录写入失败：{err}"));
        }

        if phase.kind.is_focus() {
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[derive(Clone, Default)]
    struct SharedSink(Rc<RefCell<Vec<SessionRecord>>>);

    impl SharedSink {
        fn records(&self) -> Vec<SessionRecord> {
            self.0.borrow().clone()
        }
    }

    impl SessionSink for SharedSink {
        fn write(&mut self, record: &SessionRecord) -> std::io::Result<()> {
            self.0.borrow_mut().push(record.clone());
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

        let records = sink.records();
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

        // 暂停 840 秒后，专注需要再走 1440 秒才完成。
        app.tick(t0 + Duration::from_secs(2339));
        assert_eq!(app.phase.kind, PhaseKind::Focus);
        app.tick(t0 + Duration::from_secs(2340));
        assert_eq!(app.phase.kind, PhaseKind::ShortBreak);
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
        let records = sink.records();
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
        assert!(sink.records().is_empty());
    }

    #[test]
    fn focus_at_threshold_is_persisted() {
        let (mut app, sink, t0) = setup();
        app.quit_now(t0 + Duration::from_secs(MIN_RECORDED_FOCUS_SECS));
        let records = sink.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].actual_secs, MIN_RECORDED_FOCUS_SECS);
    }

    #[test]
    fn short_completed_focus_is_skipped_but_break_is_recorded() {
        let settings = Settings::from_minutes(4, 1);
        let sink = SharedSink::default();
        let t0 = Instant::now();
        let mut app = App::new(settings, Box::new(sink.clone()), t0);

        // 4 分钟专注自然完成，但不足 5 分钟，不写入。
        app.tick(t0 + Duration::from_secs(4 * 60));
        assert_eq!(app.phase.kind, PhaseKind::ShortBreak);
        assert!(sink.records().is_empty());

        // 休息不受阈值限制，照常写入。
        app.tick(t0 + Duration::from_secs(4 * 60 + 60));
        let records = sink.records();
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
}
