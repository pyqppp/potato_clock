use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

/// 记录格式版本。新增字段时递增，便于将来迁移旧数据。
pub const SCHEMA_VERSION: u32 = 1;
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

pub trait SessionSink {
    fn write(&mut self, record: &SessionRecord) -> io::Result<()>;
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
}

impl SessionSink for FileSink {
    fn write(&mut self, record: &SessionRecord) -> io::Result<()> {
        let line = serde_json::to_string(record).map_err(io::Error::other)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(line.as_bytes())?;
        file.write_all(b"\n")?;
        file.flush()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use chrono::TimeZone;

    use super::*;

    fn sample_record(started_minute: u32) -> SessionRecord {
        let started_at = Local
            .with_ymd_and_hms(2026, 12, 12, 14, started_minute, 0)
            .unwrap();
        SessionRecord {
            schema: SCHEMA_VERSION,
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

    #[test]
    fn record_round_trips_through_json() {
        let record = sample_record(0);
        let text = serde_json::to_string(&record).unwrap();
        let decoded: SessionRecord = serde_json::from_str(&text).unwrap();
        assert_eq!(record, decoded);
        assert_eq!(decoded.kind, PhaseKind::Focus);
        assert!(text.contains("\"kind\":\"focus\""));
        assert!(text.contains("\"schema\":1"));
    }

    #[test]
    fn file_sink_appends_one_line_per_record() {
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
        sink.write(&sample_record(0)).unwrap();
        sink.write(&sample_record(1)).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        for line in lines {
            let decoded: SessionRecord = serde_json::from_str(line).unwrap();
            assert_eq!(decoded.planned_secs, 1500);
        }

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn make_id_contains_millis() {
        let at = Local.with_ymd_and_hms(2026, 12, 12, 14, 3, 11).unwrap();
        let id = make_id(&at);
        assert!(id.starts_with("20261212T140311"));
        assert_eq!(id.len(), "20261212T140311000".len());
    }
}
