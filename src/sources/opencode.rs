use crate::domain::{Session, Turn};
use crate::sources::sqlite::{normalize_unix_ts, query_json, summarize_json_args, table_exists};
use crate::sources::LogSource;
use crate::state::State;
use anyhow::Result;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;

pub struct OpenCodeSource {
    db_path: PathBuf,
}

impl OpenCodeSource {
    pub fn new(db_path: PathBuf) -> Self {
        Self { db_path }
    }
}

impl LogSource for OpenCodeSource {
    fn name(&self) -> &'static str {
        "opencode"
    }

    fn scan(&self, state: &State) -> Result<Vec<Session>> {
        if !self.db_path.exists() {
            return Ok(Vec::new());
        }

        if table_exists(&self.db_path, "session_v2")? {
            self.scan_v2(state)
        } else if table_exists(&self.db_path, "session")? {
            self.scan_v1(state)
        } else {
            Ok(Vec::new())
        }
    }
}

impl OpenCodeSource {
    fn scan_v2(&self, state: &State) -> Result<Vec<Session>> {
        let session_rows = query_json(
            &self.db_path,
            "SELECT id, directory, time_updated FROM session_v2 WHERE parent_id IS NULL ORDER BY time_updated ASC;",
        )?;

        let mut sessions = Vec::new();
        for row in session_rows {
            let Some(id) = row.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let directory = row
                .get("directory")
                .and_then(|v| v.as_str())
                .unwrap_or("opencode");
            let last_activity = row
                .get("time_updated")
                .and_then(|v| v.as_i64())
                .map(normalize_unix_ts)
                .unwrap_or(0);

            let key = format!("{}:{}", self.name(), id);
            if state.is_session_processed(&key, last_activity) {
                continue;
            }

            let escaped_id = id.replace('\'', "''");
            let msg_rows = query_json(
                &self.db_path,
                &format!(
                    "SELECT id, type, data FROM session_message WHERE session_id = '{}' AND type IN ('user', 'assistant') ORDER BY seq ASC;",
                    escaped_id
                ),
            )?;
            let part_rows = query_json(
                &self.db_path,
                &format!(
                    "SELECT message_id, type, data FROM session_part WHERE session_id = '{}' ORDER BY ordinal ASC;",
                    escaped_id
                ),
            )?;

            let mut parts_by_msg: HashMap<String, Vec<(String, Value)>> = HashMap::new();
            for p in part_rows {
                let Some(mid) = p.get("message_id").and_then(|v| v.as_str()) else {
                    continue;
                };
                let ptype = p
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let data = parse_json_field(p.get("data"));
                parts_by_msg
                    .entry(mid.to_string())
                    .or_default()
                    .push((ptype, data));
            }

            let mut turns = Vec::new();
            for msg in msg_rows {
                let msg_id = msg.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let role = msg.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let data = parse_json_field(msg.get("data"));

                match role {
                    "user" => {
                        if let Some(text) = data.get("text").and_then(|v| v.as_str()) {
                            let t = text.trim();
                            if !t.is_empty() {
                                turns.push(Turn::User {
                                    text: t.to_string(),
                                });
                            }
                        } else if let Some(parts) = parts_by_msg.get(msg_id) {
                            extract_parts_into_turns(parts, true, &mut turns);
                        }
                    }
                    "assistant" => {
                        if let Some(content_arr) = data.get("content").and_then(|v| v.as_array()) {
                            extract_content_blocks(content_arr, &mut turns);
                        }
                        if let Some(parts) = parts_by_msg.get(msg_id) {
                            extract_parts_into_turns(parts, false, &mut turns);
                        }
                    }
                    _ => {}
                }
            }

            if !turns.is_empty() {
                sessions.push(Session {
                    id: id.to_string(),
                    source: self.name().to_string(),
                    project_path: PathBuf::from(directory),
                    last_activity,
                    turns,
                });
            }
        }

        Ok(sessions)
    }

    fn scan_v1(&self, state: &State) -> Result<Vec<Session>> {
        let session_rows = query_json(
            &self.db_path,
            "SELECT id, directory, time_updated FROM session WHERE parent_id IS NULL ORDER BY time_updated ASC;",
        )?;

        let mut sessions = Vec::new();
        for row in session_rows {
            let Some(id) = row.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let directory = row
                .get("directory")
                .and_then(|v| v.as_str())
                .unwrap_or("opencode");
            let last_activity = row
                .get("time_updated")
                .and_then(|v| v.as_i64())
                .map(normalize_unix_ts)
                .unwrap_or(0);

            let key = format!("{}:{}", self.name(), id);
            if state.is_session_processed(&key, last_activity) {
                continue;
            }

            let escaped_id = id.replace('\'', "''");
            let msg_rows = query_json(
                &self.db_path,
                &format!(
                    "SELECT id, data FROM message WHERE session_id = '{}' ORDER BY time_created ASC;",
                    escaped_id
                ),
            )?;
            let part_rows = query_json(
                &self.db_path,
                &format!(
                    "SELECT message_id, data FROM part WHERE session_id = '{}' ORDER BY time_created ASC;",
                    escaped_id
                ),
            )?;

            let mut parts_by_msg: HashMap<String, Vec<(String, Value)>> = HashMap::new();
            for p in part_rows {
                let Some(mid) = p.get("message_id").and_then(|v| v.as_str()) else {
                    continue;
                };
                let data = parse_json_field(p.get("data"));
                let ptype = data
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                parts_by_msg
                    .entry(mid.to_string())
                    .or_default()
                    .push((ptype, data));
            }

            let mut turns = Vec::new();
            for msg in msg_rows {
                let msg_id = msg.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let data = parse_json_field(msg.get("data"));
                let role = data.get("role").and_then(|v| v.as_str()).unwrap_or("");
                if let Some(parts) = parts_by_msg.get(msg_id) {
                    match role {
                        "user" => extract_parts_into_turns(parts, true, &mut turns),
                        "assistant" => extract_parts_into_turns(parts, false, &mut turns),
                        _ => {}
                    }
                }
            }

            if !turns.is_empty() {
                sessions.push(Session {
                    id: id.to_string(),
                    source: self.name().to_string(),
                    project_path: PathBuf::from(directory),
                    last_activity,
                    turns,
                });
            }
        }

        Ok(sessions)
    }
}

fn parse_json_field(val: Option<&Value>) -> Value {
    match val {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
        Some(v) => v.clone(),
        None => Value::Null,
    }
}

fn extract_parts_into_turns(parts: &[(String, Value)], is_user: bool, turns: &mut Vec<Turn>) {
    for (ptype, data) in parts {
        match ptype.as_str() {
            "text" => {
                if let Some(t) = data.get("text").and_then(|v| v.as_str()) {
                    let trimmed = t.trim();
                    if !trimmed.is_empty() {
                        if is_user {
                            turns.push(Turn::User {
                                text: trimmed.to_string(),
                            });
                        } else {
                            turns.push(Turn::Assistant {
                                text: trimmed.to_string(),
                            });
                        }
                    }
                }
            }
            "tool" | "tool-invocation" if !is_user => {
                let name = data
                    .get("tool")
                    .or_else(|| data.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Tool")
                    .to_string();
                let input = data
                    .get("state")
                    .and_then(|s| s.get("input"))
                    .or_else(|| data.get("input"))
                    .unwrap_or(&Value::Null);
                let summary = summarize_json_args(input);
                turns.push(Turn::ToolCall { name, summary });
            }
            _ => {}
        }
    }
}

fn extract_content_blocks(blocks: &[Value], turns: &mut Vec<Turn>) {
    for block in blocks {
        let btype = block.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match btype {
            "text" => {
                if let Some(t) = block.get("text").and_then(|v| v.as_str()) {
                    let trimmed = t.trim();
                    if !trimmed.is_empty() {
                        turns.push(Turn::Assistant {
                            text: trimmed.to_string(),
                        });
                    }
                }
            }
            "tool-call" | "tool_use" | "tool" => {
                let name = block
                    .get("toolName")
                    .or_else(|| block.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Tool")
                    .to_string();
                let input = block
                    .get("input")
                    .or_else(|| block.get("args"))
                    .unwrap_or(&Value::Null);
                let summary = summarize_json_args(input);
                turns.push(Turn::ToolCall { name, summary });
            }
            _ => {}
        }
    }
}
