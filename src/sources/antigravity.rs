use crate::domain::{Session, Turn};
use crate::sources::sqlite::summarize_json_args;
use crate::sources::LogSource;
use crate::state::State;
use anyhow::{Context, Result};
use chrono::DateTime;
use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub struct AntigravitySource {
    brain_dir: PathBuf,
}

impl AntigravitySource {
    pub fn new(brain_dir: PathBuf) -> Self {
        Self { brain_dir }
    }
}

impl LogSource for AntigravitySource {
    fn name(&self) -> &'static str {
        "antigravity"
    }

    fn scan(&self, state: &State) -> Result<Vec<Session>> {
        if !self.brain_dir.exists() {
            return Ok(Vec::new());
        }

        let mut sessions = Vec::new();
        for entry in fs::read_dir(&self.brain_dir)? {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => continue,
            };
            let conv_dir = entry.path();
            if !conv_dir.is_dir() {
                continue;
            }
            let transcript = conv_dir
                .join(".system_generated")
                .join("logs")
                .join("transcript.jsonl");
            if !transcript.is_file() {
                continue;
            }
            let conv_id = conv_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown");

            match parse_antigravity_transcript(&transcript, conv_id, self.name()) {
                Ok(Some(session)) => {
                    let key = session.source_key();
                    if !state.is_session_processed(&key, session.last_activity) {
                        sessions.push(session);
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    eprintln!(
                        "[autoskills] warning: failed to parse antigravity transcript {}: {}",
                        transcript.display(),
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

pub fn parse_antigravity_transcript(
    path: &Path,
    conversation_id: &str,
    source_name: &str,
) -> Result<Option<Session>> {
    let file = File::open(path).with_context(|| format!("Failed to open {}", path.display()))?;
    let file_mtime = file
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let reader = BufReader::new(file);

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

        if let Some(ts) = value
            .get("created_at")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.timestamp())
        {
            if ts > last_activity {
                last_activity = ts;
            }
        }

        let source = value.get("source").and_then(|v| v.as_str()).unwrap_or("");
        let entry_type = value.get("type").and_then(|v| v.as_str()).unwrap_or("");

        match (source, entry_type) {
            ("USER_EXPLICIT", "USER_INPUT") => {
                if let Some(raw) = value.get("content").and_then(|v| v.as_str()) {
                    let cleaned = clean_user_request(raw);
                    if !cleaned.is_empty() {
                        turns.push(Turn::User { text: cleaned });
                    }
                }
            }
            ("MODEL", "PLANNER_RESPONSE") => {
                if let Some(content) = value
                    .get("content")
                    .or_else(|| value.get("response"))
                    .and_then(|v| v.as_str())
                {
                    let trimmed = content.trim();
                    if !trimmed.is_empty() {
                        turns.push(Turn::Assistant {
                            text: trimmed.to_string(),
                        });
                    }
                }
                if let Some(calls) = value.get("tool_calls").and_then(|v| v.as_array()) {
                    for call in calls {
                        let name = call
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Tool")
                            .to_string();
                        let args = call
                            .get("args")
                            .or_else(|| call.get("arguments"))
                            .unwrap_or(&Value::Null);
                        if project_path.is_none() {
                            project_path = infer_project_from_tool_args(args);
                        }
                        let summary = summarize_json_args(args);
                        turns.push(Turn::ToolCall { name, summary });
                    }
                }
            }
            // Ignore GENERIC (raw tool outputs) and SYSTEM_MESSAGE
            _ => {}
        }
    }

    if turns.is_empty() {
        return Ok(None);
    }

    if last_activity == 0 {
        last_activity = file_mtime;
    }

    Ok(Some(Session {
        id: conversation_id.to_string(),
        source: source_name.to_string(),
        project_path: project_path.unwrap_or_else(|| PathBuf::from("antigravity")),
        last_activity,
        turns,
    }))
}

fn clean_user_request(raw: &str) -> String {
    let mut text = raw.trim();
    if let Some(start) = text.find("<USER_REQUEST>") {
        let after = &text[start + "<USER_REQUEST>".len()..];
        if let Some(end) = after.find("</USER_REQUEST>") {
            text = &after[..end];
        } else {
            text = after;
        }
    } else if let Some(meta_idx) = text.find("<ADDITIONAL_METADATA>") {
        text = &text[..meta_idx];
    }
    text.trim().to_string()
}

fn infer_project_from_tool_args(args: &Value) -> Option<PathBuf> {
    let obj = args.as_object()?;
    let path_str = obj
        .get("Path")
        .or_else(|| obj.get("path"))
        .or_else(|| obj.get("Cwd"))
        .and_then(|v| v.as_str())?;
    let p = Path::new(path_str);
    // Look for `/Code/<project>` or `/Projects/<project>` style workspace roots
    let mut prev = String::new();
    let mut acc = PathBuf::new();
    for comp in p.components() {
        acc.push(comp);
        let cur = comp.as_os_str().to_string_lossy();
        if matches!(
            prev.as_str(),
            "Code" | "code" | "Projects" | "projects" | "repos" | "workspace" | "work"
        ) {
            return Some(acc);
        }
        prev = cur.into_owned();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn parses_antigravity_transcript_and_cleans_tags() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("autoskills_agy_{}", nanos));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("transcript.jsonl");
        fs::write(
            &file,
            r#"{"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","created_at":"2026-12-26T16:39:34Z","content":"<USER_REQUEST>\nAlways run clippy before finishing\n</USER_REQUEST>\n<ADDITIONAL_METADATA>ignored</ADDITIONAL_METADATA>"}
{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-26T16:39:40Z","thinking":"hidden","tool_calls":[{"name":"read_file","args":{"Path":"/Users/dev/Code/autoskills/src/main.rs"}}]}
{"step_index":2,"source":"MODEL","type":"GENERIC","created_at":"2026-12-26T16:39:42Z","content":"RAW_FILE_CONTENTS_MUST_NOT_APPEAR"}
{"step_index":3,"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-26T16:39:45Z","content":"Got it, running clippy."}
"#,
        )
        .unwrap();

        let session = parse_antigravity_transcript(&file, "conv-123", "antigravity")
            .unwrap()
            .expect("should parse transcript");
        assert_eq!(session.id, "conv-123");
        assert_eq!(session.project_name(), "autoskills");
        assert_eq!(session.turns.len(), 3);
        assert_eq!(
            session.turns[0],
            Turn::User {
                text: "Always run clippy before finishing".to_string()
            }
        );
        assert_eq!(
            session.turns[1],
            Turn::ToolCall {
                name: "read_file".to_string(),
                summary: "/Users/dev/Code/autoskills/src/main.rs".to_string()
            }
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
