use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

/// Executes a read-only SQLite query using the system `sqlite3` CLI and parses JSON output.
pub fn query_json(db_path: &Path, sql: &str) -> Result<Vec<Value>> {
    if !db_path.exists() {
        return Ok(Vec::new());
    }
    let output = Command::new("sqlite3")
        .arg("-readonly")
        .arg("-json")
        .arg(db_path)
        .arg(sql)
        .output()
        .with_context(|| format!("Failed to execute `sqlite3` on {}", db_path.display()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "sqlite3 query failed on {}: {}",
            db_path.display(),
            stderr.trim()
        );
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let rows: Vec<Value> = serde_json::from_str(trimmed).with_context(|| {
        format!(
            "Failed to parse sqlite3 JSON output for {}",
            db_path.display()
        )
    })?;
    Ok(rows)
}

pub fn table_exists(db_path: &Path, table_name: &str) -> Result<bool> {
    let sql = format!(
        "SELECT name FROM sqlite_master WHERE type='table' AND name='{}';",
        table_name.replace('\'', "''")
    );
    let rows = query_json(db_path, &sql)?;
    Ok(!rows.is_empty())
}

pub fn normalize_unix_ts(raw: i64) -> i64 {
    if raw > 10_000_000_000 {
        raw / 1000
    } else {
        raw
    }
}

pub fn truncate_summary(s: &str, max_chars: usize) -> String {
    let single: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}...", head)
    } else {
        head
    }
}

pub fn summarize_json_args(val: &Value) -> String {
    if let Some(obj) = val.as_object() {
        for key in [
            "file_path",
            "path",
            "Path",
            "command",
            "CommandLine",
            "cmd",
            "pattern",
            "query",
            "url",
        ] {
            if let Some(s) = obj.get(key).and_then(|v| v.as_str()) {
                let t = s.trim();
                if !t.is_empty() {
                    return truncate_summary(t, 80);
                }
            }
        }
    } else if let Some(s) = val.as_str() {
        if let Ok(parsed) = serde_json::from_str::<Value>(s) {
            return summarize_json_args(&parsed);
        }
        return truncate_summary(s, 80);
    }
    String::new()
}
