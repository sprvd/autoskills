use anyhow::{Context, Result};
use serde_json::{json, Map, Value};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const AGY_HOOK_KEY: &str = "autoskills-check";
const HERMES_HOOK_FILENAME: &str = "autoskills-check.sh";
const OPENCODE_PLUGIN_FILENAME: &str = "autoskills-check.js";

pub fn install_all() -> Result<Vec<String>> {
    let home = PathBuf::from(env::var("HOME").context("HOME environment variable is not set")?);
    let exe = env::current_exe().context("Failed to locate current autoskills executable")?;
    let exe_str = exe.to_string_lossy().to_string();

    let mut report = Vec::new();

    // 1. Antigravity (~/.gemini/config/hooks.json)
    if home.join(".gemini").exists() {
        let path = home.join(".gemini").join("config").join("hooks.json");
        install_antigravity_hook(&path, &exe_str)?;
        report.push(format!(
            "Antigravity: installed SessionStart hook in {}",
            path.display()
        ));
    }

    // 2. Claude Code (~/.claude/settings.json)
    if home.join(".claude").exists() {
        let path = home.join(".claude").join("settings.json");
        install_claude_hook(&path, &exe_str)?;
        report.push(format!(
            "Claude Code: installed SessionStart hook in {}",
            path.display()
        ));
    }

    // 3. Hermes (~/.hermes/hooks/autoskills-check.sh)
    if home.join(".hermes").exists() {
        let path = home
            .join(".hermes")
            .join("hooks")
            .join(HERMES_HOOK_FILENAME);
        install_hermes_hook(&path, &exe_str)?;
        report.push(format!(
            "Hermes: installed hook script at {}",
            path.display()
        ));
    }

    // 4. OpenCode (~/.config/opencode/plugins/autoskills-check.js)
    if home.join(".config").join("opencode").exists() {
        let path = home
            .join(".config")
            .join("opencode")
            .join("plugins")
            .join(OPENCODE_PLUGIN_FILENAME);
        install_opencode_plugin(&path, &exe_str)?;
        report.push(format!("OpenCode: installed plugin at {}", path.display()));
    }

    // 5. Codex note
    if home.join(".codex").exists() {
        report.push(
            "Codex: skills sync via `autoskills sync` (~/.codex/skills); SessionStart shell hooks are not natively configured in config.toml."
                .to_string(),
        );
    }

    if report.is_empty() {
        report.push("No supported agent config directories found in $HOME.".to_string());
    }

    Ok(report)
}

pub fn uninstall_all() -> Result<Vec<String>> {
    let home = PathBuf::from(env::var("HOME").context("HOME environment variable is not set")?);
    let mut report = Vec::new();

    let agy_path = home.join(".gemini").join("config").join("hooks.json");
    if uninstall_antigravity_hook(&agy_path)? {
        report.push(format!(
            "Antigravity: removed hook from {}",
            agy_path.display()
        ));
    }

    let claude_path = home.join(".claude").join("settings.json");
    if uninstall_claude_hook(&claude_path)? {
        report.push(format!(
            "Claude Code: removed hook from {}",
            claude_path.display()
        ));
    }

    let hermes_path = home
        .join(".hermes")
        .join("hooks")
        .join(HERMES_HOOK_FILENAME);
    if hermes_path.exists() {
        fs::remove_file(&hermes_path)?;
        report.push(format!("Hermes: removed {}", hermes_path.display()));
    }

    let opencode_path = home
        .join(".config")
        .join("opencode")
        .join("plugins")
        .join(OPENCODE_PLUGIN_FILENAME);
    if opencode_path.exists() {
        fs::remove_file(&opencode_path)?;
        report.push(format!("OpenCode: removed {}", opencode_path.display()));
    }

    if report.is_empty() {
        report.push("No installed autoskills hooks found.".to_string());
    }

    Ok(report)
}

pub fn status_all() -> Result<Vec<String>> {
    let home = PathBuf::from(env::var("HOME").context("HOME environment variable is not set")?);
    let mut report = Vec::new();

    let agy_path = home.join(".gemini").join("config").join("hooks.json");
    let agy_installed = read_json_object(&agy_path)
        .map(|obj| obj.contains_key(AGY_HOOK_KEY))
        .unwrap_or(false);
    report.push(format!(
        "Antigravity ({}): {}",
        agy_path.display(),
        if agy_installed {
            "installed"
        } else {
            "not installed"
        }
    ));

    let claude_path = home.join(".claude").join("settings.json");
    let claude_installed = has_claude_hook(&claude_path);
    report.push(format!(
        "Claude Code ({}): {}",
        claude_path.display(),
        if claude_installed {
            "installed"
        } else {
            "not installed"
        }
    ));

    let hermes_path = home
        .join(".hermes")
        .join("hooks")
        .join(HERMES_HOOK_FILENAME);
    report.push(format!(
        "Hermes ({}): {}",
        hermes_path.display(),
        if hermes_path.exists() {
            "installed"
        } else {
            "not installed"
        }
    ));

    let opencode_path = home
        .join(".config")
        .join("opencode")
        .join("plugins")
        .join(OPENCODE_PLUGIN_FILENAME);
    report.push(format!(
        "OpenCode ({}): {}",
        opencode_path.display(),
        if opencode_path.exists() {
            "installed"
        } else {
            "not installed"
        }
    ));

    Ok(report)
}

fn read_json_object(path: &Path) -> Result<Map<String, Value>> {
    if !path.exists() {
        return Ok(Map::new());
    }
    let raw =
        fs::read_to_string(path).with_context(|| format!("Failed to read {}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Map::new());
    }
    let val: Value = serde_json::from_str(&raw)
        .with_context(|| format!("Failed to parse JSON in {}", path.display()))?;
    match val {
        Value::Object(map) => Ok(map),
        _ => anyhow::bail!("Expected JSON object in {}", path.display()),
    }
}

fn write_json_object(path: &Path, map: &Map<String, Value>) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let pretty = serde_json::to_string_pretty(&Value::Object(map.clone()))?;
    fs::write(path, format!("{}\n", pretty))
        .with_context(|| format!("Failed to write {}", path.display()))?;
    Ok(())
}

pub fn install_antigravity_hook(path: &Path, exe: &str) -> Result<()> {
    let mut root = read_json_object(path)?;
    let cmd = format!("\"{}\" check --format antigravity", exe);
    root.insert(
        AGY_HOOK_KEY.to_string(),
        json!({
            "SessionStart": [
                {
                    "type": "command",
                    "command": cmd,
                    "timeout": 10
                }
            ]
        }),
    );
    write_json_object(path, &root)
}

pub fn uninstall_antigravity_hook(path: &Path) -> Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let mut root = read_json_object(path)?;
    let removed = root.remove(AGY_HOOK_KEY).is_some();
    if removed {
        write_json_object(path, &root)?;
    }
    Ok(removed)
}

pub fn install_claude_hook(path: &Path, exe: &str) -> Result<()> {
    let mut root = read_json_object(path)?;
    let hooks_obj = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(hooks_map) = hooks_obj.as_object_mut() else {
        anyhow::bail!("`hooks` field in {} is not a JSON object", path.display());
    };
    let session_start = hooks_map
        .entry("SessionStart")
        .or_insert_with(|| Value::Array(Vec::new()));
    let Some(arr) = session_start.as_array_mut() else {
        anyhow::bail!(
            "`hooks.SessionStart` in {} is not a JSON array",
            path.display()
        );
    };

    // Remove existing autoskills entries to stay idempotent
    arr.retain(|entry| !is_autoskills_claude_entry(entry));

    let cmd = format!("\"{}\" check --project \"$(basename \"$PWD\")\"", exe);
    arr.push(json!({
        "hooks": [
            {
                "type": "command",
                "command": cmd
            }
        ]
    }));

    write_json_object(path, &root)
}

pub fn uninstall_claude_hook(path: &Path) -> Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let mut root = read_json_object(path)?;
    let mut removed = false;
    if let Some(arr) = root
        .get_mut("hooks")
        .and_then(|h| h.as_object_mut())
        .and_then(|m| m.get_mut("SessionStart"))
        .and_then(|s| s.as_array_mut())
    {
        let before = arr.len();
        arr.retain(|entry| !is_autoskills_claude_entry(entry));
        removed = arr.len() != before;
    }
    if removed {
        write_json_object(path, &root)?;
    }
    Ok(removed)
}

fn has_claude_hook(path: &Path) -> bool {
    let Ok(root) = read_json_object(path) else {
        return false;
    };
    root.get("hooks")
        .and_then(|h| h.get("SessionStart"))
        .and_then(|s| s.as_array())
        .map(|arr| arr.iter().any(is_autoskills_claude_entry))
        .unwrap_or(false)
}

fn is_autoskills_claude_entry(entry: &Value) -> bool {
    entry
        .get("hooks")
        .and_then(|h| h.as_array())
        .map(|list| {
            list.iter().any(|item| {
                item.get("command")
                    .and_then(|c| c.as_str())
                    .map(|s| s.contains("autoskills") && s.contains("check"))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

fn install_hermes_hook(path: &Path, exe: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let script = format!(
        "#!/usr/bin/env sh\n\"{}\" check --project \"$(basename \"$PWD\")\"\n",
        exe
    );
    fs::write(path, script)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)?;
    }
    Ok(())
}

fn install_opencode_plugin(path: &Path, exe: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let escaped_exe = exe.replace('\\', "\\\\").replace('"', "\\\"");
    let js = format!(
        r#"import {{ execFileSync }} from "node:child_process";
import {{ basename }} from "node:path";

export const AutoskillsCheckPlugin = async ({{ directory }}) => {{
  let injected = false;
  return {{
    "experimental.chat.system.transform": async (_input, output) => {{
      if (injected) return;
      injected = true;
      try {{
        const project = basename(directory || process.cwd());
        const notice = execFileSync("{exe}", ["check", "--project", project], {{
          encoding: "utf8",
          timeout: 5000,
        }}).trim();
        if (notice) {{
          output.system.push(notice);
        }}
      }} catch {{
        // fail open
      }}
    }},
  }};
}};
"#,
        exe = escaped_exe
    );
    fs::write(path, js)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("autoskills_hooks_{}_{}", name, nanos));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn antigravity_and_claude_hooks_merge_and_uninstall_cleanly() {
        let dir = temp_dir("merge");

        let agy_file = dir.join("hooks.json");
        fs::write(&agy_file, r#"{"existing-hook":{"Stop":[]}}"#).unwrap();
        install_antigravity_hook(&agy_file, "/usr/local/bin/autoskills").unwrap();
        let obj = read_json_object(&agy_file).unwrap();
        assert!(obj.contains_key("existing-hook"));
        assert!(obj.contains_key(AGY_HOOK_KEY));
        assert!(uninstall_antigravity_hook(&agy_file).unwrap());
        let obj_after = read_json_object(&agy_file).unwrap();
        assert!(obj_after.contains_key("existing-hook"));
        assert!(!obj_after.contains_key(AGY_HOOK_KEY));

        let claude_file = dir.join("settings.json");
        fs::write(&claude_file, r#"{"theme":"dark"}"#).unwrap();
        install_claude_hook(&claude_file, "/usr/local/bin/autoskills").unwrap();
        assert!(has_claude_hook(&claude_file));
        assert!(uninstall_claude_hook(&claude_file).unwrap());
        assert!(!has_claude_hook(&claude_file));
        let claude_after = read_json_object(&claude_file).unwrap();
        assert_eq!(
            claude_after.get("theme").and_then(|v| v.as_str()),
            Some("dark")
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
