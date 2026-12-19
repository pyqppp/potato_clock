use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::record::data_dir;

const DEFAULT_BASE_URL: &str = "https://api.deepseek.com/v1";
const DEFAULT_MODEL: &str = "deepseek-flash";
const DEFAULT_EFFORT: &str = "high";
const DEFAULT_TIMEOUT_SECS: u64 = 30;
const DEFAULT_MAX_TOKENS: u32 = 4000;
const DEFAULT_TEMPERATURE: f64 = 0.2;
const MAX_SUMMARY_POINTS: usize = 60;

const SYSTEM_PROMPT: &str = r#"你是番茄钟里的笔记整理助手。用户会给你“当前总结列表”和“新记录”。
请把新记录合并进当前列表，输出更新后的完整列表：
1. 可以改写、合并、拆分、删除重复项，但不要丢失仍然有效的信息。
2. 连续相关的一串疑问视为一个问题组，只生成一个待确认项，不要按问号机械拆分。
3. 每条必须以简短的“标注：”开头，例如“待办：”“待确认：”。同类条目必须复用当前列表已有的标注，不要写近义变体（已有“待确认：”时不要写“待确认问题：”）。
4. 如果确实出现当前列表没有的新类别，可以新增一个简短标注，之后必须沿用。
5. 每条只表达一个事项，简洁，使用与输入相同的语言。
6. 只输出 JSON，不要代码块或解释，格式：{"points":["标注：内容","标注：内容"]}"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiConfig {
    #[serde(default = "default_base_url")]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_effort")]
    pub reasoning_effort: String,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_temperature")]
    pub temperature: f64,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            base_url: default_base_url(),
            api_key: String::new(),
            model: default_model(),
            reasoning_effort: default_effort(),
            timeout_secs: default_timeout(),
            max_tokens: default_max_tokens(),
            temperature: default_temperature(),
        }
    }
}

fn default_base_url() -> String {
    DEFAULT_BASE_URL.to_string()
}
fn default_model() -> String {
    DEFAULT_MODEL.to_string()
}
fn default_effort() -> String {
    DEFAULT_EFFORT.to_string()
}
fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT_SECS
}
fn default_max_tokens() -> u32 {
    DEFAULT_MAX_TOKENS
}
fn default_temperature() -> f64 {
    DEFAULT_TEMPERATURE
}

#[derive(Debug, Deserialize)]
struct ConfigFile {
    ai: AiConfig,
}

pub fn config_path() -> PathBuf {
    if let Some(path) = env::var_os("POTATO_CLOCK_CONFIG")
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    data_dir().join("config.toml")
}

fn parse_config(text: &str) -> Result<AiConfig, String> {
    let mut file: ConfigFile =
        toml::from_str(text).map_err(|err| format!("配置文件格式错误：{err}"))?;
    file.ai.base_url = file.ai.base_url.trim().trim_end_matches('/').to_string();
    file.ai.model = file.ai.model.trim().to_string();
    file.ai.reasoning_effort = file.ai.reasoning_effort.trim().to_string();
    if let Ok(key) = env::var("POTATO_CLOCK_API_KEY")
        && !key.trim().is_empty()
    {
        file.ai.api_key = key;
    }
    file.ai.api_key = file.ai.api_key.trim().to_string();
    if file.ai.base_url.is_empty() {
        return Err("配置中缺少 ai.base_url".to_string());
    }
    if file.ai.model.is_empty() {
        return Err("配置中缺少 ai.model".to_string());
    }
    if file.ai.api_key.is_empty() {
        return Err("配置中缺少 ai.api_key".to_string());
    }
    Ok(file.ai)
}

pub fn load_config(path: &Path) -> Result<AiConfig, String> {
    let text = fs::read_to_string(path)
        .map_err(|err| format!("无法读取配置文件 {}：{err}", path.display()))?;
    parse_config(&text)
}

#[derive(Debug)]
struct Job {
    note_ids: Vec<String>,
    text: String,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub note_ids: Vec<String>,
    /// 成功时返回合并修订后的完整总结列表。
    pub result: Result<Vec<String>, String>,
    pub model: String,
    pub reasoning_effort: String,
}

pub struct Summarizer {
    tx: Sender<Job>,
    rx: Receiver<Outcome>,
    load_error: Option<String>,
}

impl Summarizer {
    pub fn from_default_config_with_summary(initial: Vec<String>) -> Self {
        let path = config_path();
        match load_config(&path) {
            Ok(config) => Self::new(Some(config), None, initial),
            Err(err) => Self::new(None, Some(err), initial),
        }
    }

    fn new(config: Option<AiConfig>, load_error: Option<String>, initial: Vec<String>) -> Self {
        let (job_tx, job_rx) = mpsc::channel::<Job>();
        let (out_tx, out_rx) = mpsc::channel::<Outcome>();
        let model = config
            .as_ref()
            .map_or_else(String::new, |c| c.model.clone());
        let reasoning_effort = config
            .as_ref()
            .map_or_else(String::new, |c| c.reasoning_effort.clone());

        let worker_config = config.clone();
        let worker_model = model.clone();
        let worker_effort = reasoning_effort.clone();
        let worker_error = load_error.clone();
        let _ = std::thread::Builder::new()
            .name("potato-clock-summary".to_string())
            .spawn(move || {
                // 工作线程持有当前完整总结，后续请求都基于它做修订。
                let mut current: Vec<String> = initial;
                while let Ok(job) = job_rx.recv() {
                    let result = match &worker_config {
                        Some(config) => summarize(config, &current, &job.text),
                        None => Err(worker_error
                            .clone()
                            .unwrap_or_else(|| "未配置 AI".to_string())),
                    };
                    if let Ok(points) = &result {
                        current = points.clone();
                    }
                    let outcome = Outcome {
                        note_ids: job.note_ids,
                        result,
                        model: worker_model.clone(),
                        reasoning_effort: worker_effort.clone(),
                    };
                    if out_tx.send(outcome).is_err() {
                        break;
                    }
                }
            });

        Self {
            tx: job_tx,
            rx: out_rx,
            load_error,
        }
    }

    pub fn submit(&self, note_ids: Vec<String>, text: String) {
        let _ = self.tx.send(Job { note_ids, text });
    }

    pub fn try_recv(&self) -> Option<Outcome> {
        self.rx.try_recv().ok()
    }

    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }
}

fn summarize(config: &AiConfig, previous: &[String], text: &str) -> Result<Vec<String>, String> {
    let url = format!("{}/chat/completions", config.base_url);
    let previous_json =
        serde_json::to_string(previous).map_err(|err| format!("构造总结上下文失败：{err}"))?;
    let user_prompt = format!(
        "当前总结列表（JSON 数组）：\n{previous_json}\n\n新记录（可能有多条，请合并处理）：\n{text}"
    );
    let payload = serde_json::json!({
        "model": config.model,
        "messages": [
            { "role": "system", "content": SYSTEM_PROMPT },
            { "role": "user", "content": user_prompt }
        ],
        "reasoning_effort": config.reasoning_effort,
        "temperature": config.temperature,
        "max_tokens": config.max_tokens
    });

    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(config.timeout_secs.max(1)))
        .build();
    let response = agent
        .post(&url)
        .set("Authorization", &format!("Bearer {}", config.api_key))
        .set("Content-Type", "application/json")
        .send_json(payload);

    let value: Value = match response {
        Ok(response) => response
            .into_json()
            .map_err(|err| format!("解析 AI 响应失败：{err}"))?,
        Err(ureq::Error::Status(code, response)) => {
            let body = response.into_string().unwrap_or_default();
            return Err(format!("HTTP {code}：{}", shorten(&body, 200)));
        }
        Err(err) => return Err(format!("请求失败：{err}")),
    };

    let content = value["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or_default();
    let points = parse_points(content);
    let normalized = normalize_summary_points(points, previous);
    if normalized.is_empty() {
        return Err("AI 返回内容无法解析为总结项".to_string());
    }
    Ok(normalized)
}

pub fn parse_points(content: &str) -> Vec<String> {
    let content = strip_code_fence(content.trim());
    if let Some(points) = parse_json_points(content)
        && !points.is_empty()
    {
        return points;
    }

    let mut points = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("```") {
            continue;
        }
        let cleaned = strip_list_marker(line);
        if !cleaned.is_empty() {
            points.push(cleaned.replace('\n', " "));
        }
    }
    points
}

fn strip_code_fence(text: &str) -> &str {
    if let Some(rest) = text.strip_prefix("```json") {
        return rest.trim_end_matches("```").trim();
    }
    if let Some(rest) = text.strip_prefix("```") {
        return rest.trim_end_matches("```").trim();
    }
    text
}

fn parse_json_points(content: &str) -> Option<Vec<String>> {
    let start = content.find(['{', '['])?;
    let end = content.rfind(['}', ']'])?;
    if start >= end {
        return None;
    }
    let value: Value = serde_json::from_str(&content[start..=end]).ok()?;
    let array = value
        .get("points")
        .and_then(Value::as_array)
        .or_else(|| value.as_array())?;
    let points: Vec<String> = array
        .iter()
        .filter_map(Value::as_str)
        .map(|point| point.trim().replace('\n', " "))
        .filter(|point| !point.is_empty())
        .collect();
    Some(points)
}

fn strip_list_marker(text: &str) -> String {
    let text = text.trim();
    for marker in ["- ", "* ", "+ ", "• ", "· "] {
        if let Some(rest) = text.strip_prefix(marker) {
            return rest.trim().to_string();
        }
    }

    let digits_end = text
        .char_indices()
        .take_while(|(_, ch)| ch.is_ascii_digit())
        .map(|(index, ch)| index + ch.len_utf8())
        .last()
        .unwrap_or(0);
    if digits_end > 0 {
        let rest = text[digits_end..].trim_start();
        for marker in [". ", "、", ") ", "．"] {
            if let Some(rest) = rest.strip_prefix(marker) {
                return rest.trim().to_string();
            }
        }
    }
    text.to_string()
}

/// 标注只取第一个中文/英文冒号前的短前缀，避免把正文里的冒号误判为标注。
fn split_label(point: &str) -> Option<(&str, &str)> {
    let index = point.find(['：', ':'])?;
    let label = point[..index].trim();
    let rest = &point[index..];
    let delimiter_len = rest.chars().next()?.len_utf8();
    let content = rest[delimiter_len..].trim();
    if label.is_empty() || content.is_empty() {
        return None;
    }
    if label.chars().count() > 8 {
        return None;
    }
    if label.chars().any(|ch| "。！？；，,.;!?".contains(ch)) {
        return None;
    }
    if label.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    Some((label, content))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Category {
    Question,
    Task,
    Idea,
    Info,
    Other,
}

fn category_of_label(label: &str) -> Category {
    let label = label.to_lowercase();
    if label.contains('问')
        || ["确认", "疑问", "待查", "核实", "是否"]
            .iter()
            .any(|keyword| label.contains(keyword))
    {
        Category::Question
    } else if ["待办", "任务", "行动", "下一步", "跟进", "处理"]
        .iter()
        .any(|keyword| label.contains(keyword))
    {
        Category::Task
    } else if ["想法", "思路", "灵感", "点子"]
        .iter()
        .any(|keyword| label.contains(keyword))
    {
        Category::Idea
    } else if ["信息", "备忘", "记录", "资料"]
        .iter()
        .any(|keyword| label.contains(keyword))
    {
        Category::Info
    } else {
        Category::Other
    }
}

fn content_looks_question(content: &str) -> bool {
    let content = content.trim();
    content.ends_with('？')
        || content.ends_with('?')
        || [
            "是否",
            "为什么",
            "为何",
            "怎么",
            "如何",
            "多少",
            "几点",
            "吗",
            "能否",
            "可否",
            "什么时候",
            "哪些",
            "有无",
        ]
        .iter()
        .any(|keyword| content.contains(keyword))
}

/// 归并近义标注并补齐缺失标注：
/// - 同类已有标注时，文字不同的近义写法统一到已有写法；
/// - 没有标注的条目按内容补“待确认”或“待办”；
/// - 确实属于新类别的标注保留，并在本次响应后续条目中复用。
pub fn normalize_summary_points(raw: Vec<String>, previous: &[String]) -> Vec<String> {
    let mut known: Vec<String> = Vec::new();
    for point in previous {
        if let Some((label, _)) = split_label(point) {
            let label = label.to_string();
            if !known.contains(&label) {
                known.push(label);
            }
        }
    }
    let mut category_labels: Vec<(Category, String)> = known
        .iter()
        .map(|label| (category_of_label(label), label.clone()))
        .collect();

    let mut out: Vec<String> = Vec::new();
    for raw in raw {
        let point = strip_list_marker(raw.trim());
        if point.is_empty() {
            continue;
        }
        let (label, content) = match split_label(&point) {
            Some((label, content)) => (label.to_string(), content.to_string()),
            None => {
                let category = if content_looks_question(&point) {
                    Category::Question
                } else {
                    Category::Task
                };
                let label = category_labels
                    .iter()
                    .find(|(known_category, _)| *known_category == category)
                    .map(|(_, label)| label.clone())
                    .unwrap_or_else(|| match category {
                        Category::Question => "待确认".to_string(),
                        _ => "待办".to_string(),
                    });
                (label, point.clone())
            }
        };

        let mut canonical = label.clone();
        if !known.contains(&canonical) {
            let category = category_of_label(&canonical);
            if let Some((_, existing)) = category_labels.iter().find(|(known_category, _)| {
                *known_category == category && *known_category != Category::Other
            }) {
                canonical = existing.clone();
            } else if let Some(existing) = known
                .iter()
                .find(|existing| existing.contains(&canonical) || canonical.contains(*existing))
            {
                canonical = existing.clone();
            } else {
                known.push(canonical.clone());
                category_labels.push((category, canonical.clone()));
            }
        }

        let item = format!("{canonical}：{content}");
        if !out.contains(&item) {
            out.push(item);
        }
        if out.len() >= MAX_SUMMARY_POINTS {
            break;
        }
    }
    out
}

fn shorten(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    let mut chars = trimmed.chars();
    let short: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_points() {
        let points = parse_points(r#"{"points":["待办：提交周报","待确认：确认例会时间"]}"#);
        assert_eq!(points, vec!["待办：提交周报", "待确认：确认例会时间"]);
    }

    #[test]
    fn parses_fenced_json() {
        let content = "```json\n{\"points\":[\"待办：一条\"]}\n```";
        assert_eq!(parse_points(content), vec!["待办：一条"]);
    }

    #[test]
    fn parses_numbered_lines_when_json_missing() {
        let content = "1. 待办：提交周报\n2. 待确认：确认例会时间";
        assert_eq!(
            parse_points(content),
            vec!["待办：提交周报", "待确认：确认例会时间"]
        );
    }

    #[test]
    fn normalizes_variant_labels() {
        let previous = vec!["待确认：A".to_string(), "待办：B".to_string()];
        let raw = vec![
            "待确认问题：C".to_string(),
            "待办事项：D".to_string(),
            "确认：E".to_string(),
        ];
        assert_eq!(
            normalize_summary_points(raw, &previous),
            vec!["待确认：C", "待办：D", "待确认：E"]
        );
    }

    #[test]
    fn adds_missing_labels() {
        let raw = vec![
            "记得下班前提交周报".to_string(),
            "下周例会改到几点？".to_string(),
        ];
        assert_eq!(
            normalize_summary_points(raw, &[]),
            vec!["待办：记得下班前提交周报", "待确认：下周例会改到几点？"]
        );
    }

    #[test]
    fn keeps_new_category_and_reuses_it() {
        let raw = vec!["想法：做一个复盘".to_string(), "思路：先列清单".to_string()];
        assert_eq!(
            normalize_summary_points(raw, &[]),
            vec!["想法：做一个复盘", "想法：先列清单"]
        );
    }

    #[test]
    fn strips_numbering_before_normalizing() {
        let raw = vec!["1. 待确认：一周内是否有限额".to_string()];
        assert_eq!(
            normalize_summary_points(raw, &[]),
            vec!["待确认：一周内是否有限额"]
        );
    }

    #[test]
    fn config_requires_api_key() {
        let text = "[ai]\nbase_url = \"https://api.deepseek.com/v1\"\n";
        let err = parse_config(text).unwrap_err();
        assert!(err.contains("api_key"), "{err}");
    }

    #[test]
    fn config_parses_defaults_and_overrides() {
        let text = r#"
[ai]
api_key = "sk-test"
model = "deepseek-flash"
reasoning_effort = "high"
"#;
        let config = parse_config(text).unwrap();
        assert_eq!(config.base_url, "https://api.deepseek.com/v1");
        assert_eq!(config.model, "deepseek-flash");
        assert_eq!(config.reasoning_effort, "high");
        assert_eq!(config.timeout_secs, 30);
        assert_eq!(config.max_tokens, 4000);
    }
}
