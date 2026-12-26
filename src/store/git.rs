use anyhow::{bail, Context, Result};
use std::path::Path;
use std::process::Command;

pub fn init_repo(repo_dir: &Path) -> Result<()> {
    if repo_dir.join(".git").exists() {
        return Ok(());
    }
    let output = Command::new("git")
        .arg("init")
        .current_dir(repo_dir)
        .output()
        .context("Failed to execute `git init`")?;
    if !output.status.success() {
        bail!(
            "`git init` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

pub fn stage_and_commit(repo_dir: &Path, paths: &[&Path], message: &str) -> Result<()> {
    let mut add_cmd = Command::new("git");
    add_cmd.arg("add").arg("--").current_dir(repo_dir);
    for p in paths {
        add_cmd.arg(p);
    }
    let add_out = add_cmd.output().context("Failed to execute `git add`")?;
    if !add_out.status.success() {
        bail!(
            "`git add` failed: {}",
            String::from_utf8_lossy(&add_out.stderr).trim()
        );
    }

    let commit_out = Command::new("git")
        .args(["commit", "-m", message])
        .current_dir(repo_dir)
        .output()
        .context("Failed to execute `git commit`")?;
    if !commit_out.status.success() {
        bail!(
            "`git commit` failed: {}",
            String::from_utf8_lossy(&commit_out.stderr).trim()
        );
    }

    Ok(())
}
