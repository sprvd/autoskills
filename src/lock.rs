use anyhow::{Context, Result};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub struct FileLock {
    path: PathBuf,
}

impl FileLock {
    pub fn acquire(home_dir: &Path) -> Result<Self> {
        let lock_path = home_dir.join(".lock");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
            .with_context(|| {
                format!(
                    "Could not acquire lock at {}. Another autoskills process may be running.",
                    lock_path.display()
                )
            })?;

        let pid = std::process::id();
        let _ = writeln!(file, "pid={}", pid);

        Ok(Self { path: lock_path })
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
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
        let dir = std::env::temp_dir().join(format!("autoskills_lock_{}_{}", name, nanos));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn lock_prevents_concurrent_acquire_and_releases_on_drop() {
        let dir = temp_dir("raii");
        {
            let _lock = FileLock::acquire(&dir).expect("first lock should succeed");
            assert!(dir.join(".lock").exists());
            assert!(FileLock::acquire(&dir).is_err(), "second lock should fail");
        }
        assert!(!dir.join(".lock").exists(), "lock removed on drop");
        let _lock2 = FileLock::acquire(&dir).expect("lock after drop should succeed");
        drop(_lock2);
        let _ = fs::remove_dir_all(&dir);
    }
}
