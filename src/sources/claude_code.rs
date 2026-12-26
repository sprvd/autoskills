use crate::domain::{Session, Turn};
use crate::sources::LogSource;
use crate::state::State;
use anyhow::{Context, Result};
use chrono::DateTime;
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

pub struct ClaudeCodeSource {
    root_dir: PathBuf,
}

impl ClaudeCodeSource {
    pub fn new(root_dir: PathBuf) -> Self {
        Self { root_dir }
    }
}

impl LogSource for ClaudeCodeSource {
    fn name(&self) -> &'static str {
        "claude_code"
    }

    fn scan(&self, state: &State) -> Result<Vec<Session>> {
        if !self.root_dir.exists() {
            return Ok(Vec::new());
        }

        let mut sessions = Vec::new();

        for entry in WalkDir::new(&self.root_dir)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("jsonl") {
                continue;
            }
            if is_subagent_log(path) {
                continue;
            }

            match parse_session_file(path, self.name()) {
                Ok(Some(session)) => {
                    let key = session.source_key();
                    if !state.is_session_processed(&key, session.last_activity) {
                        sessions.push(session);
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    eprintln!(
                        "[autoskills] warning: failed to parse {}: {}",
                        path.display(),
                        err
                    );
                }
            }
        }

        sessions.sort_by(|a, b| {
            a.last_activity
                .cmp(&b.last_activity)
                .then_with(|| a.id.cmp(&b.id))
        });

        Ok(sessions)
    }
}

fn is_subagent_log(path: &Path) -> bool {
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
        if stem.starts_with("agent-") {
            return true;
        }
    }
    path.components()
        .any(|c| c.as_os_str().to_str() == Some("subagents"))
}

pub fn parse_session_file(path: &Path, source_name: &str) -> Result<Option<Session>> {
    let file = File::open(path).with_context(|| format!("Failed to open {}", path.display()))?;
    let file_mtime = file
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let reader = BufReader::new(file);

    let mut session_id: Option<String> = None;
    let mut project_path: Option<PathBuf> = None;
    let mut last_activity: i64 = 0;
    let mut turns: Vec<Turn> = Vec::new();
    let mut tool_use_indices: HashMap<String, usize> = HashMap::new();

    for line_res in reader.lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => continue,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };

        if session_id.is_none() {
            if let Some(sid) = value.get("sessionId").and_then(|v| v.as_str()) {
                if !sid.is_empty() {
                    session_id = Some(sid.to_string());
                }
            }
        }

        if project_path.is_none() {
            if let Some(cwd) = value.get("cwd").and_then(|v| v.as_str()) {
                if !cwd.is_empty() {
                    project_path = Some(PathBuf::from(cwd));
                }
            }
        }

        if let Some(ts) = parse_timestamp(&value) {
            if ts > last_activity {
                last_activity = ts;
            }
        }

        if value
            .get("isMeta")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            continue;
        }

        let entry_type = value.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let message = match value.get("message") {
            Some(m) => m,
            None => continue,
        };
        let role = message
            .get("role")
            .and_then(|v| v.as_str())
            .unwrap_or(entry_type);

        let content = match message.get("content") {
            Some(c) => c,
            None => continue,
        };

        match role {
            "user" => extract_user_turns(content, &mut turns, &tool_use_indices),
            "assistant" => extract_assistant_turns(content, &mut turns, &mut tool_use_indices),
            _ => {}
        }
    }

    if turns.is_empty() {
        return Ok(None);
    }

    let id = session_id.unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string()
    });

    let project_path = project_path.unwrap_or_else(|| {
        path.parent()
            .and_then(|p| p.file_name())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("unknown"))
    });

    if last_activity == 0 {
        last_activity = file_mtime;
    }

    Ok(Some(Session {
        id,
        source: source_name.to_string(),
        project_path,
        last_activity,
        turns,
    }))
}

fn parse_timestamp(value: &Value) -> Option<i64> {
    let ts_val = value.get("timestamp")?;
    if let Some(s) = ts_val.as_str() {
        DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|dt| dt.timestamp())
    } else if let Some(n) = ts_val.as_i64() {
        // Handle milliseconds vs seconds
        if n > 10_000_000_000 {
            Some(n / 1000)
        } else {
            Some(n)
        }
    } else {
        None
    }
}

fn extract_user_turns(
    content: &Value,
    turns: &mut Vec<Turn>,
    tool_use_indices: &HashMap<String, usize>,
) {
    match content {
        Value::String(s) => {
            let text = s.trim();
            if !text.is_empty() {
                turns.push(Turn::User {
                    text: text.to_string(),
                });
            }
        }
        Value::Array(items) => {
            let mut text_parts: Vec<&str> = Vec::new();
            for item in items {
                let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match item_type {
                    "text" => {
                        if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                            let trimmed = t.trim();
                            if !trimmed.is_empty() {
                                text_parts.push(trimmed);
                            }
                        }
                    }
                    "tool_result" => {
                        // Never include raw tool_result output in digest; only annotate errors on the matching ToolCall.
                        let is_error = item
                            .get("is_error")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        if is_error {
                            if let Some(tool_id) = item.get("tool_use_id").and_then(|v| v.as_str())
                            {
                                if let Some(&idx) = tool_use_indices.get(tool_id) {
                                    if let Some(Turn::ToolCall { summary, .. }) =
                                        turns.get_mut(idx)
                                    {
                                        if !summary.contains("-> error") {
                                            if summary.is_empty() {
                                                summary.push_str("-> error");
                                            } else {
                                                summary.push_str(" -> error");
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if !text_parts.is_empty() {
                turns.push(Turn::User {
                    text: text_parts.join("\n"),
                });
            }
        }
        _ => {}
    }
}

fn extract_assistant_turns(
    content: &Value,
    turns: &mut Vec<Turn>,
    tool_use_indices: &mut HashMap<String, usize>,
) {
    match content {
        Value::String(s) => {
            let text = s.trim();
            if !text.is_empty() {
                turns.push(Turn::Assistant {
                    text: text.to_string(),
                });
            }
        }
        Value::Array(items) => {
            for item in items {
                let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match item_type {
                    "text" => {
                        if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                            let trimmed = t.trim();
                            if !trimmed.is_empty() {
                                turns.push(Turn::Assistant {
                                    text: trimmed.to_string(),
                                });
                            }
                        }
                    }
                    "tool_use" => {
                        let name = item
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Tool")
                            .to_string();
                        let summary = summarize_tool_input(&name, item.get("input"));
                        let idx = turns.len();
                        turns.push(Turn::ToolCall { name, summary });
                        if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                            tool_use_indices.insert(id.to_string(), idx);
                        }
                    }
                    // Ignore "thinking" and other internal blocks
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn summarize_tool_input(tool_name: &str, input: Option<&Value>) -> String {
    let Some(obj) = input.and_then(|v| v.as_object()) else {
        return String::new();
    };

    let candidate = match tool_name {
        "Read" | "Write" | "Edit" | "MultiEdit" => obj
            .get("file_path")
            .or_else(|| obj.get("path"))
            .and_then(|v| v.as_str()),
        "Bash" => obj.get("command").and_then(|v| v.as_str()),
        "Grep" | "Glob" => obj
            .get("pattern")
            .or_else(|| obj.get("path"))
            .and_then(|v| v.as_str()),
        "WebFetch" => obj.get("url").and_then(|v| v.as_str()),
        "WebSearch" => obj.get("query").and_then(|v| v.as_str()),
        _ => obj
            .get("file_path")
            .or_else(|| obj.get("path"))
            .or_else(|| obj.get("command"))
            .or_else(|| obj.get("pattern"))
            .and_then(|v| v.as_str()),
    };

    match candidate {
        Some(raw) => truncate_single_line(raw, 80),
        None => String::new(),
    }
}

fn truncate_single_line(s: &str, max_chars: usize) -> String {
    let single: String = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = single.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}...", truncated)
    } else {
        truncated
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn write_temp_jsonl(name: &str, content: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("autoskills_claude_{}_{}", name, nanos));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("abc123.jsonl");
        fs::write(&file, content).unwrap();
        file
    }

    #[test]
    fn parses_claude_code_jsonl_and_strips_tool_results() {
        let jsonl = r#"
{"type":"user","sessionId":"sess-1","cwd":"/Users/dev/my-app","timestamp":"2026-12-26T17:00:00Z","message":{"role":"user","content":"Install lodash"}}
{"type":"assistant","sessionId":"sess-1","cwd":"/Users/dev/my-app","timestamp":"2026-12-26T17:00:05Z","message":{"role":"assistant","content":[{"type":"thinking","text":"secret thinking"},{"type":"text","text":"Running npm install"},{"type":"tool_use","id":"tu_1","name":"Bash","input":{"command":"npm install lodash"}}]}}
{"type":"user","sessionId":"sess-1","cwd":"/Users/dev/my-app","timestamp":"2026-12-26T17:00:10Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu_1","is_error":true,"content":"HUGE RAW OUTPUT THAT MUST NOT APPEAR"}]}}
{"type":"user","sessionId":"sess-1","cwd":"/Users/dev/my-app","timestamp":"2026-12-26T17:00:20Z","message":{"role":"user","content":"Stop! Always use pnpm, not npm."}}
{"type":"assistant","sessionId":"sess-1","cwd":"/Users/dev/my-app","timestamp":"2026-12-26T17:00:25Z","message":{"role":"assistant","content":[{"type":"text","text":"Got it, using pnpm."}]}}
"#;

        let path = write_temp_jsonl("parse", jsonl);
        let session = parse_session_file(&path, "claude_code")
            .unwrap()
            .expect("should parse session");

        assert_eq!(session.id, "sess-1");
        assert_eq!(session.project_name(), "my-app");
        assert_eq!(session.turns.len(), 5);
        assert_eq!(
            session.turns[0],
            Turn::User {
                text: "Install lodash".to_string()
            }
        );
        assert_eq!(
            session.turns[2],
            Turn::ToolCall {
                name: "Bash".to_string(),
                summary: "npm install lodash -> error".to_string()
            }
        );
        assert_eq!(
            session.turns[3],
            Turn::User {
                text: "Stop! Always use pnpm, not npm.".to_string()
            }
        );

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
