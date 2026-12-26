pub mod openai;
pub mod prompt;

use crate::config::{HarnessConfig, HarnessMode};
use anyhow::{bail, Context, Result};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub trait Harness {
    fn run(&self, prompt: &str) -> Result<String>;
}

pub fn build_harness(config: &HarnessConfig) -> Result<Box<dyn Harness>> {
    match config.mode {
        HarnessMode::Command => Ok(Box::new(CommandHarness::new(
            config.command.clone(),
            config.timeout_seconds,
        ))),
        HarnessMode::Openai => Ok(Box::new(openai::OpenAiHarness::from_config(config)?)),
    }
}

pub struct CommandHarness {
    command: String,
    timeout: Duration,
}

impl CommandHarness {
    pub fn new(command: String, timeout_seconds: u64) -> Self {
        Self {
            command,
            timeout: Duration::from_secs(timeout_seconds.max(1)),
        }
    }
}

impl Harness for CommandHarness {
    fn run(&self, prompt: &str) -> Result<String> {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/C", &self.command]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", &self.command]);
            c
        };

        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("Failed to spawn harness command: {}", self.command))?;

        let mut stdin = child.stdin.take().context("Failed to open harness stdin")?;
        let mut stdout = child
            .stdout
            .take()
            .context("Failed to open harness stdout")?;
        let mut stderr = child
            .stderr
            .take()
            .context("Failed to open harness stderr")?;

        let prompt_bytes = prompt.as_bytes().to_vec();
        let writer_handle = thread::spawn(move || -> std::io::Result<()> {
            stdin.write_all(&prompt_bytes)?;
            stdin.flush()?;
            Ok(())
        });

        let stdout_handle = thread::spawn(move || -> std::io::Result<Vec<u8>> {
            let mut buf = Vec::new();
            stdout.read_to_end(&mut buf)?;
            Ok(buf)
        });

        let stderr_handle = thread::spawn(move || -> std::io::Result<Vec<u8>> {
            let mut buf = Vec::new();
            stderr.read_to_end(&mut buf)?;
            Ok(buf)
        });

        let deadline = Instant::now() + self.timeout;
        let status = loop {
            if let Some(status) = child
                .try_wait()
                .context("Failed to poll harness subprocess")?
            {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                bail!(
                    "Harness command timed out after {} seconds: {}",
                    self.timeout.as_secs(),
                    self.command
                );
            }
            thread::sleep(Duration::from_millis(50));
        };

        let _ = writer_handle.join();
        let stdout_bytes = stdout_handle
            .join()
            .map_err(|_| anyhow::anyhow!("stdout reader thread panicked"))??;
        let stderr_bytes = stderr_handle
            .join()
            .map_err(|_| anyhow::anyhow!("stderr reader thread panicked"))??;

        if !status.success() {
            let err_text = String::from_utf8_lossy(&stderr_bytes);
            bail!(
                "Harness command failed with {}: {}",
                status,
                err_text.trim()
            );
        }

        let output = String::from_utf8(stdout_bytes)
            .context("Harness produced non-UTF-8 output on stdout")?;
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_harness_pipes_stdin_to_stdout() {
        let harness = CommandHarness::new("cat".to_string(), 5);
        let out = harness.run("hello harness").expect("cat should succeed");
        assert_eq!(out, "hello harness");
    }

    #[test]
    fn command_harness_enforces_timeout() {
        let harness = CommandHarness::new("sleep 5".to_string(), 1);
        let err = harness.run("").expect_err("should time out");
        assert!(err.to_string().contains("timed out"));
    }
}
