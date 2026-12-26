use anyhow::{bail, Context, Result};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Symlinks accepted skills (`<slug>/SKILL.md` directories) into a target skills directory.
pub fn link_skills_to_dir(
    source_skills_dir: &Path,
    target_skills_dir: &Path,
) -> Result<Vec<PathBuf>> {
    if !source_skills_dir.exists() {
        return Ok(Vec::new());
    }
    fs::create_dir_all(target_skills_dir).with_context(|| {
        format!(
            "Failed to create target skills directory {}",
            target_skills_dir.display()
        )
    })?;

    let mut created = Vec::new();
    for entry in fs::read_dir(source_skills_dir)? {
        let entry = entry?;
        let src = entry.path();
        if !src.is_dir() || !src.join("SKILL.md").is_file() {
            continue;
        }
        let Some(skill_name) = src.file_name() else {
            continue;
        };
        let dst = target_skills_dir.join(skill_name);
        if dst.exists() || dst.symlink_metadata().is_ok() {
            continue;
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&src, &dst).with_context(|| {
                format!("Failed to symlink {} -> {}", src.display(), dst.display())
            })?;
            created.push(dst);
        }
    }

    Ok(created)
}

/// Syncs accepted `_global` skills to standard global agent skill directories
/// (or invokes `npx skills add` when `via_npx` is true).
pub fn sync_global_skills(store_home: &Path, via_npx: bool) -> Result<Vec<String>> {
    let global_dir = store_home.join("projects").join("_global");
    let global_skills_dir = global_dir.join("skills");
    if !global_skills_dir.exists() {
        return Ok(vec!["No global skills found to sync.".to_string()]);
    }

    if via_npx {
        let output = Command::new("npx")
            .args([
                "--yes",
                "skills",
                "add",
                &global_dir.to_string_lossy(),
                "--global",
                "--yes",
            ])
            .output()
            .context("Failed to execute `npx skills add`")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("`npx skills add` failed: {}", stderr.trim());
        }
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Ok(vec![format!(
            "Synced global skills via `npx skills add`.\n{}",
            stdout
        )]);
    }

    let home = env::var("HOME").context("HOME environment variable is not set")?;
    let home_path = PathBuf::from(home);

    // Sync into ~/.agents/skills (universal standard) + any installed agent skill directories
    let candidate_targets: Vec<(&str, PathBuf, bool)> = vec![
        (
            "Universal (~/.agents/skills)",
            home_path.join(".agents").join("skills"),
            true,
        ),
        (
            "Antigravity (~/.gemini/config/skills)",
            home_path.join(".gemini").join("config").join("skills"),
            home_path.join(".gemini").exists(),
        ),
        (
            "Codex (~/.codex/skills)",
            home_path.join(".codex").join("skills"),
            home_path.join(".codex").exists(),
        ),
        (
            "Claude Code (~/.claude/skills)",
            home_path.join(".claude").join("skills"),
            home_path.join(".claude").exists(),
        ),
        (
            "Hermes (~/.hermes/skills)",
            home_path.join(".hermes").join("skills"),
            home_path.join(".hermes").exists(),
        ),
    ];

    let mut report = Vec::new();
    for (label, target_dir, enabled) in candidate_targets {
        if !enabled {
            continue;
        }
        let created = link_skills_to_dir(&global_skills_dir, &target_dir)?;
        report.push(format!("{}: {} new link(s)", label, created.len()));
    }

    Ok(report)
}

/// Links accepted project-scoped skills into `<project_dir>/.agents/skills`.
pub fn sync_project_skills(
    store_home: &Path,
    project_name: &str,
    project_root: &Path,
) -> Result<Vec<PathBuf>> {
    let source = store_home
        .join("projects")
        .join(project_name)
        .join("skills");
    let target = project_root.join(".agents").join("skills");
    link_skills_to_dir(&source, &target)
}
