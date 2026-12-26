use crate::domain::{Session, Turn};
use crate::sources::sqlite::{normalize_unix_ts, query_json, summarize_json_args, table_exists};
use crate::sources::LogSource;
use crate::state::State;
use anyhow::Result;
use serde_json::Value;
use std::path::PathBuf;

pub struct HermesSource {
    db_path: PathBuf,
}

impl HermesSource {
    pub fn new(db_path: PathBuf) -> Self {
        Self { db_path }
    }
}

impl LogSource for HermesSource {
    fn name(&self) -> &'static str {
        "hermes"
    }

    fn scan(&self, state: &State) -> Result<Vec<Session>> {
        if !self.db_path.exists() {
            return Ok(Vec::new());
        }
        if !table_exists(&self.db_path, "sessions")? || !table_exists(&self.db_path, "messages")? {
            return Ok(Vec::new());
        }

        let session_rows = query_json(
            &self.db_path,
            "SELECT id, cwd, started_at, ended_at FROM sessions WHERE source NOT IN ('cron', 'subagent') AND parent_session_id IS NULL ORDER BY started_at ASC;",
        )?;

        let mut sessions = Vec::new();
        for row in session_rows {
            let Some(id) = row.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let cwd = row
                .get("cwd")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("hermes");

            let started_at = extract_ts(row.get("started_at")).unwrap_or(0);
            let ended_at = extract_ts(row.get("ended_at")).unwrap_or(0);

            let escaped_id = id.replace('\'', "''");
            let msg_rows = query_json(
                &self.db_path,
                &format!(
                    "SELECT role, content, tool_calls, timestamp FROM messages WHERE session_id = '{}' AND active = 1 AND role IN ('user', 'assistant') ORDER BY id ASC;",
                    escaped_id
                ),
            )?;

            let mut last_activity = started_at.max(ended_at);
            let mut turns = Vec::new();

            for msg in msg_rows {
                if let Some(ts) = extract_ts(msg.get("timestamp")) {
                    if ts > last_activity {
                        last_activity = ts;
                    }
                }
                let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("");
                let content = msg
                    .get("content")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");

                match role {
                    "user" => {
                        if !content.is_empty() {
                            turns.push(Turn::User {
                                text: content.to_string(),
                            });
                        }
                    }
                    "assistant" => {
                        if !content.is_empty() {
                            turns.push(Turn::Assistant {
                                text: content.to_string(),
                            });
                        }
                        if let Some(tc_str) = msg.get("tool_calls").and_then(|v| v.as_str()) {
                            extract_hermes_tool_calls(tc_str, &mut turns);
                        }
                    }
                    _ => {}
                }
            }

            if turns.is_empty() {
                continue;
            }

            let key = format!("{}:{}", self.name(), id);
            if state.is_session_processed(&key, last_activity) {
                continue;
            }

            sessions.push(Session {
                id: id.to_string(),
                source: self.name().to_string(),
                project_path: PathBuf::from(cwd),
                last_activity,
                turns,
            });
        }

        sessions.sort_by(|a, b| {
            a.last_activity
                .cmp(&b.last_activity)
                .then_with(|| a.id.cmp(&b.id))
        });

        Ok(sessions)
    }
}

fn extract_ts(val: Option<&Value>) -> Option<i64> {
    let v = val?;
    if let Some(i) = v.as_i64() {
        Some(normalize_unix_ts(i))
    } else {
        v.as_f64().map(|f| normalize_unix_ts(f as i64))
    }
}

fn extract_hermes_tool_calls(raw: &str, turns: &mut Vec<Turn>) {
    let Ok(Value::Array(calls)) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    for call in calls {
        let func = call.get("function").unwrap_or(&call);
        let name = func
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Tool")
            .to_string();
        let args = func
            .get("arguments")
            .or_else(|| func.get("args"))
            .unwrap_or(&Value::Null);
        let summary = summarize_json_args(args);
        turns.push(Turn::ToolCall { name, summary });
    }
}
