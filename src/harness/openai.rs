use crate::config::HarnessConfig;
use crate::harness::Harness;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct OpenAiHarness {
    endpoint: String,
    model: String,
    api_key: Option<String>,
    temperature: f32,
    timeout_seconds: u64,
}

impl OpenAiHarness {
    pub fn from_config(cfg: &HarnessConfig) -> Result<Self> {
        let base = cfg
            .api_base
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("https://api.openai.com/v1");
        let endpoint = normalize_endpoint(base);

        let model = cfg
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context(
                "Harness mode is `openai`, but `harness.model` is not set in config.toml",
            )?
            .to_string();

        let api_key = resolve_api_key(cfg)?;
        let temperature = cfg.temperature.unwrap_or(0.2);

        Ok(Self {
            endpoint,
            model,
            api_key,
            temperature,
            timeout_seconds: cfg.timeout_seconds.max(1),
        })
    }
}

fn normalize_endpoint(base: &str) -> String {
    let trimmed = base.trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else {
        format!("{}/chat/completions", trimmed)
    }
}

fn resolve_api_key(cfg: &HarnessConfig) -> Result<Option<String>> {
    if let Some(ref direct) = cfg.api_key {
        let t = direct.trim();
        if !t.is_empty() {
            return Ok(Some(t.to_string()));
        }
    }
    if let Some(ref env_name) = cfg.api_key_env {
        let env_name = env_name.trim();
        if !env_name.is_empty() {
            if let Ok(val) = env::var(env_name) {
                let t = val.trim();
                if !t.is_empty() {
                    return Ok(Some(t.to_string()));
                }
            }
        }
    }
    Ok(None)
}

struct TempCurlHeaderFile {
    path: PathBuf,
}

impl TempCurlHeaderFile {
    fn create(api_key: &str) -> Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = env::temp_dir().join(format!(
            "autoskills_curl_auth_{}_{}.cfg",
            std::process::id(),
            nanos
        ));

        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }

        let mut file = opts
            .open(&path)
            .with_context(|| format!("Failed to create temp curl header file {}", path.display()))?;
        let escaped = api_key.replace('\\', "\\\\").replace('"', "\\\"");
        writeln!(file, "header = \"Authorization: Bearer {}\"", escaped)?;
        Ok(Self { path })
    }
}

impl Drop for TempCurlHeaderFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Harness for OpenAiHarness {
    fn run(&self, prompt: &str) -> Result<String> {
        let payload = json!({
            "model": self.model,
            "temperature": self.temperature,
            "messages": [
                {
                    "role": "user",
                    "content": prompt
                }
            ]
        });
        let payload_bytes = serde_json::to_vec(&payload)?;

        let _auth_file_guard = match &self.api_key {
            Some(key) => Some(TempCurlHeaderFile::create(key)?),
            None => None,
        };

        let mut cmd = Command::new("curl");
        cmd.args([
            "--silent",
            "--show-error",
            "--max-time",
            &self.timeout_seconds.to_string(),
            "-X",
            "POST",
            "-H",
            "Content-Type: application/json",
            "--data-binary",
            "@-",
            "-w",
            "\n%{http_code}",
        ]);
        if let Some(ref guard) = _auth_file_guard {
            cmd.arg("-K").arg(&guard.path);
        }
        cmd.arg(&self.endpoint)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .context("Failed to spawn `curl` for OpenAI-compatible harness")?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(&payload_bytes)
                .context("Failed to write JSON payload to curl stdin")?;
        }

        let output = child
            .wait_with_output()
            .context("Failed while waiting for curl")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!(
                "OpenAI-compatible request failed ({}): {}",
                output.status,
                stderr.trim()
            );
        }

        let raw_stdout = String::from_utf8(output.stdout)
            .context("OpenAI-compatible API returned non-UTF-8 response")?;
        let (body, status_str) = raw_stdout
            .rsplit_once('\n')
            .unwrap_or((raw_stdout.as_str(), ""));
        let status_code: u16 = status_str.trim().parse().unwrap_or(0);

        if !(200..300).contains(&status_code) {
            let preview: String = body.chars().take(400).collect();
            bail!(
                "OpenAI-compatible API returned HTTP {}: {}",
                status_code,
                preview.trim()
            );
        }

        extract_chat_completion_text(body)
    }
}

pub fn extract_chat_completion_text(body: &str) -> Result<String> {
    let parsed: Value = serde_json::from_str(body)
        .context("Failed to parse JSON response from OpenAI-compatible API")?;

    let content = parsed
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|msg| msg.get("content"))
        .context("OpenAI-compatible response missing `choices[0].message.content`")?;

    match content {
        Value::String(s) => Ok(s.clone()),
        Value::Array(parts) => {
            let mut texts = Vec::new();
            for p in parts {
                if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                    texts.push(t);
                }
            }
            Ok(texts.join("\n"))
        }
        _ => bail!("Unexpected content type in OpenAI-compatible response"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_endpoint_url() {
        assert_eq!(
            normalize_endpoint("https://api.openai.com/v1"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            normalize_endpoint("http://localhost:1234/v1/"),
            "http://localhost:1234/v1/chat/completions"
        );
        assert_eq!(
            normalize_endpoint("https://openrouter.ai/api/v1/chat/completions"),
            "https://openrouter.ai/api/v1/chat/completions"
        );
    }

    #[test]
    fn extracts_content_from_chat_completion() {
        let json_str = r#"{"choices":[{"message":{"role":"assistant","content":"[]"}}]}"#;
        assert_eq!(extract_chat_completion_text(json_str).unwrap(), "[]");
    }
}
