use crate::domain::{Session, Turn};
use crate::sources::sqlite::{normalize_unix_ts, summarize_json_args};
use crate::sources::LogSource;
use crate::state::State;
use anyhow::{Context, Result};
use chrono::DateTime;
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

pub struct CodexSource {
    root_dir: PathBuf,
}

impl CodexSource {
    pub fn new(root_dir: PathBuf) -> Self {
        Self { root_dir }
    }
}

impl LogSource for CodexSource {
    fn name(&self) -> &'static str {
        "codex"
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

            match parse_codex_file(path, self.name()) {
                Ok(Some(session)) => {
                    let key = session.source_key();
                    if !state.is_session_processed(&key, session.last_activity) {
                        sessions.push(session);
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    eprintln!(
                        "[autoskills] warning: failed to parse codex log {}: {}",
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

pub fn parse_codex_file(path: &Path, source_name: &str) -> Result<Option<Session>> {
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

        if let Some(ts) = parse_ts(&value) {
            if ts > last_activity {
                last_activity = ts;
            }
        }

        let entry_type = value.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let Some(payload) = value.get("payload") else {
            continue;
        };

        match entry_type {
            "session_meta" => {
                // Skip subagent / approval reviewer threads
                if payload
                    .get("parent_thread_id")
                    .and_then(|v| v.as_str())
                    .map(|s| !s.is_empty())
                    .unwrap_or(false)
                {
                    return Ok(None);
                }
                if let Some(src) = payload.get("source") {
                    if src.is_object() {
                        return Ok(None);
                    }
                }
                if session_id.is_none() {
                    if let Some(id) = payload
                        .get("session_id")
                        .or_else(|| payload.get("id"))
                        .and_then(|v| v.as_str())
                    {
                        if !id.is_empty() {
                            session_id = Some(id.to_string());
                        }
                    }
                }
                if project_path.is_none() {
                    if let Some(cwd) = payload.get("cwd").and_then(|v| v.as_str()) {
                        if !cwd.is_empty() {
                            project_path = Some(PathBuf::from(cwd));
                        }
                    } else if let Some(first_root) = payload
                        .get("runtime_workspace_roots")
                        .and_then(|v| v.as_array())
                        .and_then(|arr| arr.first())
                        .and_then(|v| v.as_str())
                    {
                        project_path = Some(PathBuf::from(first_root));
                    }
                }
            }
            "turn_context" => {
                if project_path.is_none() {
                    if let Some(cwd) = payload.get("cwd").and_then(|v| v.as_str()) {
                        if !cwd.is_empty() {
                            project_path = Some(PathBuf::from(cwd));
                        }
                    }
                }
            }
            "response_item" => {
                let ptype = payload.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match ptype {
                    "message" => {
                        let role = payload.get("role").and_then(|v| v.as_str()).unwrap_or("");
                        let text = extract_codex_message_text(payload.get("content"));
                        if text.is_empty() {
                            continue;
                        }
                        match role {
                            "user" => {
                                if !is_injected_codex_prompt(&text) {
                                    turns.push(Turn::User { text });
                                }
                            }
                            "assistant" => {
                                turns.push(Turn::Assistant { text });
                            }
                            _ => {}
                        }
                    }
                    "function_call" | "custom_tool_call" => {
                        let name = payload
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Tool")
                            .to_string();
                        let args_val = payload
                            .get("arguments")
                            .or_else(|| payload.get("input"))
                            .unwrap_or(&Value::Null);
                        let summary = summarize_json_args(args_val);
                        turns.push(Turn::ToolCall { name, summary });
                    }
                    _ => {}
                }
            }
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
    let project_path = project_path.unwrap_or_else(|| PathBuf::from("codex"));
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

fn parse_ts(value: &Value) -> Option<i64> {
    let ts = value.get("timestamp")?;
    if let Some(s) = ts.as_str() {
        DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|dt| dt.timestamp())
    } else {
        ts.as_i64().map(normalize_unix_ts)
    }
}

fn extract_codex_message_text(content: Option<&Value>) -> String {
    let Some(content) = content else {
        return String::new();
    };
    match content {
        Value::String(s) => s.trim().to_string(),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                let itype = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if matches!(itype, "input_text" | "output_text" | "text") {
                    if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                        let trimmed = t.trim();
                        if !trimmed.is_empty() {
                            parts.push(trimmed);
                        }
                    }
                }
            }
            parts.join("\n")
        }
        _ => String::new(),
    }
}

fn is_injected_codex_prompt(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with("<environment_context>")
        || t.starts_with("<permissions instructions>")
        || t.starts_with("# AGENTS.md instructions")
        || t.starts_with("<INSTRUCTIONS>")
        || t.starts_with("The following is the Codex agent history")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn parses_codex_rollout_and_skips_subagents() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("autoskills_codex_{}", nanos));
        fs::create_dir_all(&dir).unwrap();

        let main_file = dir.join("rollout-main.jsonl");
        fs::write(
            &main_file,
            r#"{"timestamp":"2026-12-20T10:00:00Z","type":"session_meta","payload":{"session_id":"cx-1","cwd":"/Users/dev/api","source":"cli"}}
{"timestamp":"2026-12-20T10:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>ignored</environment_context>"}]}}
{"timestamp":"2026-12-20T10:00:02Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Use cargo nextest instead of cargo test"}]}}
{"timestamp":"2026-12-20T10:00:05Z","type":"response_item","payload":{"type":"function_call","name":"shell_command","arguments":"{\"command\":\"cargo nextest run\"}"}}
{"timestamp":"2026-12-20T10:00:06Z","type":"response_item","payload":{"type":"function_call_output","output":"RAW_OUTPUT_IGNORED"}}
{"timestamp":"2026-12-20T10:00:08Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done."}]}}
"#,
        )
        .unwrap();

        let session = parse_codex_file(&main_file, "codex")
            .unwrap()
            .expect("should parse main rollout");
        assert_eq!(session.id, "cx-1");
        assert_eq!(session.project_name(), "api");
        assert_eq!(session.turns.len(), 3);
        assert_eq!(
            session.turns[1],
            Turn::ToolCall {
                name: "shell_command".to_string(),
                summary: "cargo nextest run".to_string()
            }
        );

        let subagent_file = dir.join("rollout-sub.jsonl");
        fs::write(
            &subagent_file,
            r#"{"timestamp":"2026-12-20T10:00:00Z","type":"session_meta","payload":{"session_id":"cx-sub","parent_thread_id":"cx-1","cwd":"/Users/dev/api"}}
{"timestamp":"2026-12-20T10:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hello"}]}}
"#,
        )
        .unwrap();
        assert!(parse_codex_file(&subagent_file, "codex").unwrap().is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
