use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::Path;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub sessions: BTreeMap<String, SessionCursor>,
    #[serde(default)]
    pub digested_files: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionCursor {
    pub last_activity: i64,
    #[serde(default)]
    pub digest_file: Option<String>,
}

impl State {
    pub fn load(home_dir: &Path) -> Result<Self> {
        let path = home_dir.join("state.json");
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("Failed to read {}", path.display()))?;
        if raw.trim().is_empty() {
            return Ok(Self::default());
        }
        let state: State = serde_json::from_str(&raw)
            .with_context(|| format!("Failed to parse {}", path.display()))?;
        Ok(state)
    }

    pub fn save(&self, home_dir: &Path) -> Result<()> {
        let path = home_dir.join("state.json");
        let tmp_path = home_dir.join("state.json.tmp");

        let json = serde_json::to_string_pretty(self).context("Failed to serialize state")?;
        {
            let mut file = fs::File::create(&tmp_path)
                .with_context(|| format!("Failed to create {}", tmp_path.display()))?;
            file.write_all(json.as_bytes())
                .with_context(|| format!("Failed to write {}", tmp_path.display()))?;
            file.sync_all()
                .with_context(|| format!("Failed to sync {}", tmp_path.display()))?;
        }
        fs::rename(&tmp_path, &path).with_context(|| {
            format!(
                "Failed to atomically rename {} to {}",
                tmp_path.display(),
                path.display()
            )
        })?;
        Ok(())
    }

    pub fn is_session_processed(&self, source_key: &str, last_activity: i64) -> bool {
        self.sessions
            .get(source_key)
            .map(|cursor| cursor.last_activity >= last_activity)
            .unwrap_or(false)
    }

    pub fn mark_session_scanned(
        &mut self,
        source_key: String,
        last_activity: i64,
        digest_file: Option<String>,
    ) {
        self.sessions.insert(
            source_key,
            SessionCursor {
                last_activity,
                digest_file,
            },
        );
    }

    pub fn is_digest_processed(&self, filename: &str) -> bool {
        self.digested_files.contains(filename)
    }

    pub fn mark_digest_processed(&mut self, filename: String) {
        self.digested_files.insert(filename);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("autoskills_state_{}_{}", name, nanos));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn atomic_save_and_load_roundtrip() {
        let dir = temp_dir("roundtrip");
        let mut state = State::default();
        state.mark_session_scanned(
            "claude_code:abc123".to_string(),
            1700000000,
            Some("2026-12-26-my-app-abc123.md".to_string()),
        );
        state.mark_digest_processed("2026-12-26-my-app-abc123.md".to_string());

        state.save(&dir).expect("save should succeed");
        assert!(dir.join("state.json").exists());
        assert!(!dir.join("state.json.tmp").exists());

        let loaded = State::load(&dir).expect("load should succeed");
        assert!(loaded.is_session_processed("claude_code:abc123", 1700000000));
        assert!(!loaded.is_session_processed("claude_code:abc123", 1700000001));
        assert!(loaded.is_digest_processed("2026-12-26-my-app-abc123.md"));

        let _ = fs::remove_dir_all(&dir);
    }
}
