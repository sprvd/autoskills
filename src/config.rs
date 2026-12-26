use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_PROMPT_TEMPLATE: &str = r#"Ты — анализатор сессий кодингового агента.

Инструкции:
- Проанализируй очищенную переписку между пользователем и кодинговым агентом.
- Найди только моменты, где пользователь поправлял агента, выражал недовольство его подходом или задавал явное правило на будущее.
- Игнорируй разовые ошибки (опечатки, забытый импорт, локальный баг), которые не являются повторяющимся паттерном поведения.
- Игнорируй правила, которые уже покрыты списком существующих скилов.
- Классифицируй каждое найденное правило:
  - `global` — личные привычки пользователя, стиль кода, инструменты, манера общения.
  - `project` — специфика, архитектура и ограничения конкретного репозитория (`{project}`).
- Верни строго валидный JSON-массив объектов (`[]`, если ничего достойного скила нет):

[
  {
    "slug": "kebab-case-id",
    "scope": "global",
    "title": "Короткий заголовок правила",
    "trigger": "Когда применять",
    "body": "Четкая инструкция для агента",
    "evidence": "Краткое пояснение, на основе какой правки пользователя это выделено"
  }
]

Уже существующие скилы (не дублируй их):
{existing_skills}

Накопленные кандидаты (если найдена та же проблема повторно — обязательно верни ТОЧНО ТОТ ЖЕ `slug`):
{existing_candidates}

Дайджест сессии (`{source_session}`, проект `{project}`):
```markdown
{digest}
```"#;

pub const DEFAULT_CONFIG_TOML: &str = r#"[general]
idle_minutes = 15          # сессия считается завершенной после N минут тишины
min_user_messages = 3      # игнорировать короткие сессии
max_digest_chars = 12000   # жесткий лимит размера дайджеста для харнеса
min_occurrences = 2        # сколько раз проблема должна повториться в разных сессиях до попадания в proposals/

[sources]
claude_code = "~/.claude/projects"
codex = "~/.codex/sessions"
opencode = "~/.local/share/opencode/opencode.db"
antigravity = "~/.gemini/antigravity-cli/brain"
hermes = "~/.hermes/state.db"

[schedule]
# Расписание автоматических прогонов (`autoskills schedule install`):
# Можно задать либо cron-выражение (5 полей: "минута час день месяц день_недели"),
# либо interval_minutes (каждые N минут). Если заданы оба — приоритет у cron.
cron = "0 21 * * *"
# interval_minutes = 60

[harness]
# Режим: "command" (CLI через stdin/stdout) или "openai" (OpenAI-compatible /v1/chat/completions)
mode = "command"
command = "ollama run qwen2.5-coder:14b"
# Альтернативы для mode = "command":
# command = "claude -p --model haiku"
# command = "codex exec -"
# command = "python3 ~/scripts/llm_runner.py"
timeout_seconds = 120

# Настройки для mode = "openai" (OpenAI, OpenRouter, LM Studio, Ollama /v1, vLLM и др.):
# api_base = "https://api.openai.com/v1"
# model = "gpt-4o-mini"
# api_key_env = "OPENAI_API_KEY"   # имя переменной окружения с API-ключом
# api_key = ""                     # опционально: ключ напрямую (оставь пустым для локальных серверов)
# temperature = 0.2

[prompt]
# Плейсхолдеры: {project}, {source_session}, {existing_skills}, {existing_candidates}, {digest}
template = """
Ты — анализатор сессий кодингового агента.

Инструкции:
- Проанализируй очищенную переписку между пользователем и кодинговым агентом.
- Найди только моменты, где пользователь поправлял агента, выражал недовольство его подходом или задавал явное правило на будущее.
- Игнорируй разовые ошибки (опечатки, забытый импорт, локальный баг), которые не являются повторяющимся паттерном поведения.
- Игнорируй правила, которые уже покрыты списком существующих скилов.
- Классифицируй каждое найденное правило:
  - `global` — личные привычки пользователя, стиль кода, инструменты, манера общения.
  - `project` — специфика, архитектура и ограничения конкретного репозитория (`{project}`).
- Верни строго валидный JSON-массив объектов (`[]`, если ничего достойного скила нет):

[
  {
    "slug": "kebab-case-id",
    "scope": "global",
    "title": "Короткий заголовок правила",
    "trigger": "Когда применять",
    "body": "Четкая инструкция для агента",
    "evidence": "Краткое пояснение, на основе какой правки пользователя это выделено"
  }
]

Уже существующие скилы (не дублируй их):
{existing_skills}

Накопленные кандидаты (если найдена та же проблема повторно — обязательно верни ТОЧНО ТОТ ЖЕ `slug`):
{existing_candidates}

Дайджест сессии (`{source_session}`, проект `{project}`):
```markdown
{digest}
```
"""
"#;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub general: GeneralConfig,
    #[serde(default)]
    pub sources: SourcesConfig,
    #[serde(default)]
    pub schedule: ScheduleConfig,
    #[serde(default)]
    pub harness: HarnessConfig,
    #[serde(default)]
    pub prompt: PromptConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneralConfig {
    #[serde(default = "default_idle_minutes")]
    pub idle_minutes: u64,
    #[serde(default = "default_min_user_messages")]
    pub min_user_messages: usize,
    #[serde(default = "default_max_digest_chars")]
    pub max_digest_chars: usize,
    #[serde(default = "default_min_occurrences")]
    pub min_occurrences: usize,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            idle_minutes: default_idle_minutes(),
            min_user_messages: default_min_user_messages(),
            max_digest_chars: default_max_digest_chars(),
            min_occurrences: default_min_occurrences(),
        }
    }
}

fn default_idle_minutes() -> u64 {
    15
}

fn default_min_user_messages() -> usize {
    3
}

fn default_max_digest_chars() -> usize {
    12000
}

fn default_min_occurrences() -> usize {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourcesConfig {
    #[serde(default = "default_claude_code_path")]
    pub claude_code: Option<String>,
    #[serde(default = "default_codex_path")]
    pub codex: Option<String>,
    #[serde(default = "default_opencode_path")]
    pub opencode: Option<String>,
    #[serde(default = "default_antigravity_path")]
    pub antigravity: Option<String>,
    #[serde(default = "default_hermes_path")]
    pub hermes: Option<String>,
}

impl Default for SourcesConfig {
    fn default() -> Self {
        Self {
            claude_code: default_claude_code_path(),
            codex: default_codex_path(),
            opencode: default_opencode_path(),
            antigravity: default_antigravity_path(),
            hermes: default_hermes_path(),
        }
    }
}

fn default_claude_code_path() -> Option<String> {
    Some("~/.claude/projects".to_string())
}

fn default_codex_path() -> Option<String> {
    Some("~/.codex/sessions".to_string())
}

fn default_opencode_path() -> Option<String> {
    Some("~/.local/share/opencode/opencode.db".to_string())
}

fn default_antigravity_path() -> Option<String> {
    Some("~/.gemini/antigravity-cli/brain".to_string())
}

fn default_hermes_path() -> Option<String> {
    Some("~/.hermes/state.db".to_string())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScheduleConfig {
    /// 5-field cron expression, e.g. "0 21 * * *" (takes precedence over interval_minutes)
    #[serde(default)]
    pub cron: Option<String>,
    /// Periodic interval in minutes, e.g. 60
    #[serde(default)]
    pub interval_minutes: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HarnessMode {
    #[default]
    Command,
    Openai,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessConfig {
    #[serde(default)]
    pub mode: HarnessMode,
    #[serde(default = "default_harness_command")]
    pub command: String,
    #[serde(default = "default_timeout_seconds")]
    pub timeout_seconds: u64,
    #[serde(default)]
    pub api_base: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub temperature: Option<f32>,
}

impl Default for HarnessConfig {
    fn default() -> Self {
        Self {
            mode: HarnessMode::Command,
            command: default_harness_command(),
            timeout_seconds: default_timeout_seconds(),
            api_base: None,
            model: None,
            api_key_env: None,
            api_key: None,
            temperature: None,
        }
    }
}

fn default_harness_command() -> String {
    "ollama run qwen2.5-coder:14b".to_string()
}

fn default_timeout_seconds() -> u64 {
    120
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PromptConfig {
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub template_file: Option<String>,
}

impl PromptConfig {
    pub fn resolve_template(&self) -> Result<String> {
        if let Some(ref tpl) = self.template {
            let trimmed = tpl.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }
        if let Some(ref path_str) = self.template_file {
            let trimmed = path_str.trim();
            if !trimmed.is_empty() {
                let path = expand_tilde(trimmed);
                let raw = fs::read_to_string(&path).with_context(|| {
                    format!("Failed to read prompt template file {}", path.display())
                })?;
                if !raw.trim().is_empty() {
                    return Ok(raw.trim().to_string());
                }
            }
        }
        Ok(DEFAULT_PROMPT_TEMPLATE.to_string())
    }
}

impl Config {
    pub fn load(home_dir: &Path) -> Result<Self> {
        let config_path = home_dir.join("config.toml");
        if !config_path.exists() {
            anyhow::bail!(
                "Configuration file not found at {}. Run `autoskills init` first.",
                config_path.display()
            );
        }
        let raw = fs::read_to_string(&config_path)
            .with_context(|| format!("Failed to read {}", config_path.display()))?;
        let config: Config = toml::from_str(&raw)
            .with_context(|| format!("Failed to parse {}", config_path.display()))?;
        Ok(config)
    }

    pub fn claude_code_dir(&self) -> Option<PathBuf> {
        resolve_opt_path(&self.sources.claude_code)
    }

    pub fn codex_dir(&self) -> Option<PathBuf> {
        resolve_opt_path(&self.sources.codex)
    }

    pub fn opencode_db(&self) -> Option<PathBuf> {
        resolve_opt_path(&self.sources.opencode)
    }

    pub fn antigravity_dir(&self) -> Option<PathBuf> {
        resolve_opt_path(&self.sources.antigravity)
    }

    pub fn hermes_db(&self) -> Option<PathBuf> {
        resolve_opt_path(&self.sources.hermes)
    }
}

fn resolve_opt_path(opt: &Option<String>) -> Option<PathBuf> {
    opt.as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(expand_tilde)
}

pub fn autoskills_home() -> Result<PathBuf> {
    if let Ok(custom) = env::var("AUTOSKILLS_HOME") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Ok(expand_tilde(trimmed));
        }
    }
    let home = env::var("HOME").context("HOME environment variable is not set")?;
    Ok(PathBuf::from(home).join(".autoskills"))
}

pub fn expand_tilde(path: &str) -> PathBuf {
    if path == "~" {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = path.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_toml_parses() {
        let cfg: Config = toml::from_str(DEFAULT_CONFIG_TOML).expect("valid default config");
        assert_eq!(cfg.general.idle_minutes, 15);
        assert_eq!(cfg.general.min_user_messages, 3);
        assert_eq!(cfg.general.max_digest_chars, 12000);
        assert_eq!(
            cfg.sources.claude_code.as_deref(),
            Some("~/.claude/projects")
        );
        assert_eq!(cfg.harness.mode, HarnessMode::Command);
        assert_eq!(cfg.harness.command, "ollama run qwen2.5-coder:14b");
        assert_eq!(cfg.harness.timeout_seconds, 120);
        assert_eq!(cfg.schedule.cron.as_deref(), Some("0 21 * * *"));
        let tpl = cfg.prompt.resolve_template().unwrap();
        assert!(tpl.contains("{digest}"));
        assert!(tpl.contains("{existing_skills}"));
    }

    #[test]
    fn openai_harness_config_parses() {
        let raw = r#"
[harness]
mode = "openai"
api_base = "http://localhost:1234/v1"
model = "qwen2.5-coder-14b"
api_key_env = "OPENAI_API_KEY"
temperature = 0.1
timeout_seconds = 90
"#;
        let cfg: Config = toml::from_str(raw).expect("valid openai config");
        assert_eq!(cfg.harness.mode, HarnessMode::Openai);
        assert_eq!(
            cfg.harness.api_base.as_deref(),
            Some("http://localhost:1234/v1")
        );
        assert_eq!(cfg.harness.model.as_deref(), Some("qwen2.5-coder-14b"));
        assert_eq!(cfg.harness.timeout_seconds, 90);
    }
}
