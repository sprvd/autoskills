use crate::config::GeneralConfig;
use crate::domain::{Digest, Session, Turn};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

const MAX_ASSISTANT_TURN_CHARS: usize = 1500;

/// Pure function: Session -> Option<Digest>.
/// Applies idle filter, minimum user message filter, strips raw tool outputs,
/// and enforces `max_digest_chars`.
pub fn build_digest(session: &Session, config: &GeneralConfig, now_ts: i64) -> Option<Digest> {
    // 1. Idle filter
    let idle_seconds = (config.idle_minutes as i64).saturating_mul(60);
    if now_ts.saturating_sub(session.last_activity) < idle_seconds {
        return None;
    }

    // 2. Volume filter
    let user_msg_count = session
        .turns
        .iter()
        .filter(|t| matches!(t, Turn::User { text } if !text.trim().is_empty()))
        .count();
    if user_msg_count < config.min_user_messages {
        return None;
    }

    let project_name = session.project_name();
    let mut rendered = String::new();
    rendered.push_str("---\n");
    rendered.push_str(&format!("session_id: {}\n", session.id));
    rendered.push_str(&format!("source: {}\n", session.source));
    rendered.push_str(&format!("project: {}\n", project_name));
    rendered.push_str(&format!("last_activity: {}\n", session.last_activity));
    rendered.push_str("---\n\n");

    for turn in &session.turns {
        match turn {
            Turn::User { text } => {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    rendered.push_str("### User\n");
                    rendered.push_str(trimmed);
                    rendered.push_str("\n\n");
                }
            }
            Turn::Assistant { text } => {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    rendered.push_str("### Assistant\n");
                    rendered.push_str(&truncate_chars(trimmed, MAX_ASSISTANT_TURN_CHARS));
                    rendered.push_str("\n\n");
                }
            }
            Turn::ToolCall { name, summary } => {
                if summary.trim().is_empty() {
                    rendered.push_str(&format!("[Tool: {}]\n\n", name));
                } else {
                    rendered.push_str(&format!("[Tool: {} {}]\n\n", name, summary.trim()));
                }
            }
        }
    }

    let rendered_markdown = truncate_chars(&rendered, config.max_digest_chars);

    Some(Digest {
        session_id: session.id.clone(),
        source: session.source.clone(),
        project_name,
        last_activity: session.last_activity,
        rendered_markdown,
    })
}

pub fn digest_filename(digest: &Digest) -> String {
    let date = DateTime::<Utc>::from_timestamp(digest.last_activity, 0)
        .unwrap_or_else(Utc::now)
        .format("%Y-%m-%d");
    let project = sanitize_filename_segment(&digest.project_name);
    let session_id = sanitize_filename_segment(&digest.session_id);
    format!("{}-{}-{}.md", date, project, session_id)
}

pub fn parse_digest_file(content: &str, fallback_filename: &str) -> Result<Digest> {
    let mut session_id = String::new();
    let mut source = "unknown".to_string();
    let mut project_name = "unknown".to_string();
    let mut last_activity: i64 = 0;

    if let Some(rest) = content.strip_prefix("---\n") {
        if let Some(end_idx) = rest.find("\n---\n") {
            let frontmatter = &rest[..end_idx];
            for line in frontmatter.lines() {
                if let Some((key, val)) = line.split_once(':') {
                    let key = key.trim();
                    let val = val.trim().trim_matches('"').trim_matches('\'');
                    match key {
                        "session_id" => session_id = val.to_string(),
                        "source" => source = val.to_string(),
                        "project" => project_name = val.to_string(),
                        "last_activity" => {
                            if let Ok(ts) = val.parse::<i64>() {
                                last_activity = ts;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    if session_id.is_empty() {
        session_id = fallback_filename
            .strip_suffix(".md")
            .unwrap_or(fallback_filename)
            .to_string();
    }

    if content.trim().is_empty() {
        anyhow::bail!("Digest file {} is empty", fallback_filename);
    }

    Ok(Digest {
        session_id,
        source,
        project_name,
        last_activity,
        rendered_markdown: content.to_string(),
    })
}

fn sanitize_filename_segment(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "unknown".to_string()
    } else {
        trimmed.to_string()
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        let suffix = "\n...[truncated]...";
        let keep = max_chars.saturating_sub(suffix.chars().count());
        let trimmed: String = head.chars().take(keep).collect();
        format!("{}{}", trimmed, suffix)
    } else {
        head
    }
}

pub fn load_digest_from_path(path: &std::path::Path) -> Result<Digest> {
    let filename = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown.md");
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("Failed to read digest {}", path.display()))?;
    parse_digest_file(&content, filename)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_session(last_activity: i64, user_count: usize) -> Session {
        let mut turns = Vec::new();
        for i in 0..user_count {
            turns.push(Turn::User {
                text: format!("User message {}", i + 1),
            });
            turns.push(Turn::Assistant {
                text: format!("Assistant reply {}", i + 1),
            });
            turns.push(Turn::ToolCall {
                name: "Read".to_string(),
                summary: "src/main.rs".to_string(),
            });
        }
        Session {
            id: "abc123".to_string(),
            source: "claude_code".to_string(),
            project_path: PathBuf::from("/Users/dev/my-app"),
            last_activity,
            turns,
        }
    }

    #[test]
    fn skips_active_and_short_sessions() {
        let cfg = GeneralConfig {
            idle_minutes: 15,
            min_user_messages: 3,
            max_digest_chars: 12000,
            ..GeneralConfig::default()
        };
        let now = 2_000_000;

        // Too recent (5 minutes ago)
        let active = sample_session(now - 5 * 60, 4);
        assert!(build_digest(&active, &cfg, now).is_none());

        // Too short (2 user messages)
        let short = sample_session(now - 20 * 60, 2);
        assert!(build_digest(&short, &cfg, now).is_none());

        // Eligible
        let ok = sample_session(now - 20 * 60, 3);
        let digest = build_digest(&ok, &cfg, now).expect("should build digest");
        assert_eq!(digest.project_name, "my-app");
        assert!(digest
            .rendered_markdown
            .contains("[Tool: Read src/main.rs]"));
        assert!(digest.rendered_markdown.contains("User message 1"));
    }

    #[test]
    fn enforces_max_digest_chars_with_utf8() {
        let cfg = GeneralConfig {
            idle_minutes: 1,
            min_user_messages: 1,
            max_digest_chars: 120,
            ..GeneralConfig::default()
        };
        let mut session = sample_session(1000, 1);
        session.turns[0] = Turn::User {
            text: "Привет мир! ".repeat(50),
        };
        let digest = build_digest(&session, &cfg, 2000).expect("should build digest");
        assert!(digest.rendered_markdown.chars().count() <= 120);
        assert!(digest.rendered_markdown.ends_with("...[truncated]..."));
    }
}
