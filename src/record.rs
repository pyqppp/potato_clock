use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

/// 记录格式版本。新增字段或新增行类型时递增，便于将来迁移旧数据。
pub const SCHEMA_VERSION: u32 = 2;
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhaseKind {
    Focus,
    ShortBreak,
    LongBreak,
}

impl PhaseKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Focus => "专注",
            Self::ShortBreak => "短休息",
            Self::LongBreak => "长休息",
        }
    }

    pub fn is_focus(self) -> bool {
        matches!(self, Self::Focus)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RecordType {
    #[default]
    Phase,
    Note,
    NoteUpdate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NoteStatus {
    #[default]
    Pending,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsSnapshot {
    pub focus_secs: u64,
    pub break_secs: u64,
    pub long_break_secs: u64,
    pub focus_per_cycle: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub schema: u32,
    /// 旧版记录没有该字段，读取时默认按阶段记录处理。
    #[serde(default)]
    pub record_type: RecordType,
    pub id: String,
    pub kind: PhaseKind,
    pub cycle: u32,
    pub focus_in_cycle: u32,
    pub started_at: DateTime<Local>,
    pub ended_at: DateTime<Local>,
    pub planned_secs: u64,
    pub actual_secs: u64,
    pub paused_secs: u64,
    pub completed: bool,
    pub end_reason: String,
    pub settings: SettingsSnapshot,
    pub app_version: String,
}

/// 按 n 记下的一条原文，提交时立即写入。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteRecord {
    pub schema: u32,
    pub record_type: RecordType,
    pub id: String,
    /// 本次运行内的输入序号，从 1 开始；原文视图按它编号。
    pub seq: u32,
    pub text: String,
    pub created_at: DateTime<Local>,
    pub kind: PhaseKind,
    pub cycle: u32,
    pub focus_in_cycle: u32,
    /// 该记录所属阶段的 id，与 phase 行的 id 对应。
    pub phase_id: String,
    #[serde(default)]
    pub status: NoteStatus,
    pub app_version: String,
}

/// AI 总结成功或失败后追加的更新行。成功时 points 是合并修订后的完整总结列表，
/// 读取时取最新一条成功记录作为当前总结。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteUpdate {
    pub schema: u32,
    pub record_type: RecordType,
    pub id: String,
    pub status: NoteStatus,
    pub points: Vec<String>,
    pub error: Option<String>,
    pub model: String,
    pub reasoning_effort: String,
    pub updated_at: DateTime<Local>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum JournalEvent {
    Phase(SessionRecord),
    Note(NoteRecord),
    NoteUpdate(NoteUpdate),
}

/// 数据目录。macOS 上为 ~/Library/Application Support/potato_clock；
/// 可用 POTATO_CLOCK_DATA_DIR 覆盖，便于测试和迁移。
pub fn data_dir() -> PathBuf {
    if let Some(dir) = env::var_os("POTATO_CLOCK_DATA_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("potato_clock")
}

/// 记录 id 由阶段开始时间生成，精确到毫秒，同一阶段不会重复。
pub fn make_id(started_at: &DateTime<Local>) -> String {
    started_at.format("%Y%m%dT%H%M%S%3f").to_string()
}

pub fn make_note_id(created_at: &DateTime<Local>, seq: u32) -> String {
    format!("{}-n{seq}", make_id(created_at))
}

pub trait SessionSink {
    fn write(&mut self, event: JournalEvent) -> io::Result<()>;
}

pub struct FileSink {
    path: PathBuf,
}

impl FileSink {
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        Ok(Self { path })
    }

    fn append<T: Serialize>(&self, value: &T) -> io::Result<()> {
        let line = serde_json::to_string(value).map_err(io::Error::other)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(line.as_bytes())?;
        file.write_all(b"\n")?;
        file.flush()
    }
}

impl SessionSink for FileSink {
    fn write(&mut self, event: JournalEvent) -> io::Result<()> {
        match event {
            JournalEvent::Phase(record) => self.append(&record),
            JournalEvent::Note(record) => self.append(&record),
            JournalEvent::NoteUpdate(record) => self.append(&record),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use chrono::TimeZone;

    use super::*;

    fn sample_phase(started_minute: u32) -> SessionRecord {
        let started_at = Local
            .with_ymd_and_hms(2026, 12, 12, 14, started_minute, 0)
            .unwrap();
        SessionRecord {
            schema: SCHEMA_VERSION,
            record_type: RecordType::Phase,
            id: make_id(&started_at),
            kind: PhaseKind::Focus,
            cycle: 1,
            focus_in_cycle: 1,
            started_at,
            ended_at: started_at + chrono::Duration::minutes(25),
            planned_secs: 1500,
            actual_secs: 1492,
            paused_secs: 8,
            completed: true,
            end_reason: "finished".to_string(),
            settings: SettingsSnapshot {
                focus_secs: 1500,
                break_secs: 300,
                long_break_secs: 1800,
                focus_per_cycle: 4,
            },
            app_version: APP_VERSION.to_string(),
        }
    }

    fn sample_note(created_minute: u32) -> NoteRecord {
        let created_at = Local
            .with_ymd_and_hms(2026, 12, 12, 14, created_minute, 0)
            .unwrap();
        NoteRecord {
            schema: SCHEMA_VERSION,
            record_type: RecordType::Note,
            id: make_note_id(&created_at, 1),
            seq: 1,
            text: "记得下班前提交周报".to_string(),
            created_at,
            kind: PhaseKind::Focus,
            cycle: 1,
            focus_in_cycle: 1,
            phase_id: make_id(&created_at),
            status: NoteStatus::Pending,
            app_version: APP_VERSION.to_string(),
        }
    }

    fn sample_update(created_minute: u32) -> NoteUpdate {
        NoteUpdate {
            schema: SCHEMA_VERSION,
            record_type: RecordType::NoteUpdate,
            id: make_note_id(
                &Local
                    .with_ymd_and_hms(2026, 12, 12, 14, created_minute, 0)
                    .unwrap(),
                1,
            ),
            status: NoteStatus::Done,
            points: vec!["下班前提交周报".to_string()],
            error: None,
            model: "deepseek-flash".to_string(),
            reasoning_effort: "high".to_string(),
            updated_at: Local
                .with_ymd_and_hms(2026, 12, 12, 14, created_minute + 1, 0)
                .unwrap(),
        }
    }

    #[test]
    fn phase_record_round_trips_through_json() {
        let record = sample_phase(0);
        let text = serde_json::to_string(&record).unwrap();
        let decoded: SessionRecord = serde_json::from_str(&text).unwrap();
        assert_eq!(record, decoded);
        assert_eq!(decoded.kind, PhaseKind::Focus);
        assert!(text.contains("\"kind\":\"focus\""));
        assert!(text.contains("\"record_type\":\"phase\""));
        assert!(text.contains("\"schema\":2"));
    }

    #[test]
    fn old_phase_record_without_type_is_readable() {
        let record = sample_phase(0);
        let mut value = serde_json::to_value(&record).unwrap();
        value.as_object_mut().unwrap().remove("record_type");
        value
            .as_object_mut()
            .unwrap()
            .insert("schema".into(), 1.into());
        let decoded: SessionRecord = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.record_type, RecordType::Phase);
    }

    #[test]
    fn note_and_update_round_trip() {
        let note = sample_note(0);
        let text = serde_json::to_string(&note).unwrap();
        let decoded: NoteRecord = serde_json::from_str(&text).unwrap();
        assert_eq!(note, decoded);
        assert!(text.contains("\"record_type\":\"note\""));

        let update = sample_update(0);
        let text = serde_json::to_string(&update).unwrap();
        let decoded: NoteUpdate = serde_json::from_str(&text).unwrap();
        assert_eq!(update, decoded);
        assert!(text.contains("\"record_type\":\"note_update\""));
    }

    #[test]
    fn file_sink_appends_each_event_type() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!(
            "potato_clock_test_{}_{}",
            std::process::id(),
            unique
        ));
        let path = dir.join("sessions.jsonl");

        let mut sink = FileSink::new(&path).unwrap();
        sink.write(JournalEvent::Phase(sample_phase(0))).unwrap();
        sink.write(JournalEvent::Note(sample_note(1))).unwrap();
        sink.write(JournalEvent::NoteUpdate(sample_update(1)))
            .unwrap();

        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("\"record_type\":\"phase\""));
        assert!(lines[1].contains("\"record_type\":\"note\""));
        assert!(lines[2].contains("\"record_type\":\"note_update\""));
        for line in lines {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(value["schema"], 2);
        }

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn make_id_contains_millis() {
        let at = Local.with_ymd_and_hms(2026, 12, 12, 14, 3, 11).unwrap();
        let id = make_id(&at);
        assert!(id.starts_with("20261212T140311"));
        assert_eq!(id.len(), "20261212T140311000".len());
        assert_eq!(make_note_id(&at, 5), format!("{id}-n5"));
    }
}
