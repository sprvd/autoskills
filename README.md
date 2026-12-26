# autoskills

Пассивная локальная CLI-утилита на Rust, которая анализирует завершённые сессии кодинговых агентов, находит повторяющиеся правки и замечания пользователя и превращает их в переиспользуемые скилы (`SKILL.md`) — **глобальные** и **проектные**.

## Философия

- **Пассивность:** не вмешивается в работу агента в реальном времени и не требует MCP-сервера — читает локальные логи постфактум.
- **Без замусоривания контекста:** единичные правки сначала попадают в `candidates/`, и только при повторении в разных сессиях (`min_occurrences`, по умолчанию `2`) переходят в `proposals/`.
- **Минимум токенов:** фильтрация по времени тишины, объёму сессии, вырезание сырых `tool_result` и `thinking` происходят детерминированно в Rust до вызова модели.
- **BYO-Harness + OpenAI-compatible API:** можно подключить любую CLI-команду (`agy`, `claude`, `codex`, `ollama`, свой скрипт через `stdin`/`stdout`) или любой OpenAI-совместимый `/v1/chat/completions` эндпоинт (OpenAI, OpenRouter, LM Studio, Ollama `/v1`, vLLM).
- **Git-first и стандарт `SKILL.md`:** принятые скилы хранятся в локальном Git-репозитории `~/.autoskills` в формате `<slug>/SKILL.md`, совместимом с `npx skills` и нативным обнаружением скилов агентами.

## Поддерживаемые источники логов

| Агент | Ключ в `[sources]` | Путь по умолчанию |
| --- | --- | --- |
| **Claude Code** | `claude_code` | `~/.claude/projects` |
| **Codex** | `codex` | `~/.codex/sessions` |
| **OpenCode** | `opencode` | `~/.local/share/opencode/opencode.db` |
| **Antigravity (`agy`)** | `antigravity` | `~/.gemini/antigravity-cli/brain` |
| **Hermes** | `hermes` | `~/.hermes/state.db` |

*(Любой источник можно отключить, указав `""` в `config.toml`.)*

## Установка

Требуется Rust (edition 2021+).

```bash
git clone https://github.com/daspiridonov/autoskills.git
cd autoskills
cargo install --path .
```

Если команда `autoskills` не находится, добавь `~/.cargo/bin` в `PATH`:

```bash
echo 'export PATH="$HOME/.cargo/bin:$PATH"' >> ~/.zshrc
source ~/.zshrc
```

## Быстрый старт

```bash
# 1. Инициализировать хранилище ~/.autoskills (Git-репозиторий, .gitignore, config.toml)
autoskills init

# 2. Посмотреть, какие завершённые сессии находятся (без записи и вызова LLM)
autoskills scan --dry-run

# 3. Настроить [harness] в ~/.autoskills/config.toml и запустить полный цикл
autoskills run

# 4. Посмотреть черновики, накопленных кандидатов и активные скилы
autoskills list

# 5. Принять или отклонить черновик (при accept создаётся git-коммит)
autoskills accept <slug>
autoskills reject <slug>

# 6. Синхронизировать принятые скилы во все агенты
autoskills sync          # симлинки в ~/.agents/skills, ~/.codex/skills, ~/.gemini/config/skills и др.
# или через npx skills:
autoskills sync --via-npx
```

## Команды CLI

| Команда | Описание |
| --- | --- |
| `autoskills init` | Создаёт `~/.autoskills`, инициализирует Git, пишет `.gitignore` и шаблон `config.toml`. |
| `autoskills scan [--dry-run]` | Сканирует логи агентов, фильтрует завершённые сессии и сохраняет очищенные дайджесты в `digests/`. |
| `autoskills digest [--dry-run]` | Прогоняет необработанные дайджесты через харнес и обновляет `candidates/` / `proposals/`. |
| `autoskills run [--dry-run]` | Полный цикл: `scan` → `digest` → атомарное обновление `state.json`. |
| `autoskills list` | Показывает черновики (`proposals/`), кандидатов (`candidates/` с прогрессом `N/M`) и активные скилы (`projects/`). |
| `autoskills check [--project <name>] [--format text\|antigravity]` | Проверяет наличие черновиков для `_global` и проекта; если пусто — завершается молча (`exit 0`). |
| `autoskills accept <slug>` | Переносит черновик/кандидата в `projects/<scope>/skills/<slug>/SKILL.md` и делает `git commit`. |
| `autoskills reject <slug>` | Удаляет черновик или кандидата. |
| `autoskills sync [--via-npx] [--project <name>] [--target <dir>]` | Синхронизирует принятые скилы в директории агентов (симлинками или через `npx skills`). |
| `autoskills hooks install\|uninstall\|status` | Устанавливает/удаляет `SessionStart`-хуки в конфигах агентов. |
| `autoskills schedule install\|uninstall\|status` | Управляет периодическим запуском `autoskills run` (macOS `launchd` / Linux `crontab`). |

## Конфигурация (`~/.autoskills/config.toml`)

Путь к хранилищу можно переопределить переменной окружения `AUTOSKILLS_HOME`.

```toml
[general]
idle_minutes = 15          # сессия считается завершённой после N минут тишины
min_user_messages = 3      # игнорировать слишком короткие сессии
max_digest_chars = 12000   # лимит размера дайджеста для харнеса
min_occurrences = 2        # порог повторений в разных сессиях до попадания в proposals/

[sources]
claude_code = "~/.claude/projects"
codex = "~/.codex/sessions"
opencode = "~/.local/share/opencode/opencode.db"
antigravity = "~/.gemini/antigravity-cli/brain"
hermes = "~/.hermes/state.db"

[schedule]
# Задай cron (5 полей) ИЛИ interval_minutes, затем выполни `autoskills schedule install`
cron = "0 21 * * *"
# interval_minutes = 60

[harness]
# Вариант 1: CLI-команда (принимает промпт на stdin, отдаёт ответ в stdout)
mode = "command"
command = 'agy --model gemini-4-hydrogen-low --disable-slash-commands -p "$(cat)"'
# Другие примеры:
# command = "ollama run qwen2.5-coder:14b"
# command = "claude -p --model haiku"
# command = "codex exec -"
timeout_seconds = 120

# Вариант 2: OpenAI-compatible API (/v1/chat/completions)
# mode = "openai"
# api_base = "http://localhost:1234/v1" # OpenAI, OpenRouter, LM Studio, Ollama /v1, vLLM
# model = "qwen2.5-coder-14b"
# api_key_env = "OPENAI_API_KEY"
# api_key = ""                          # опционально (пусто для локальных серверов)
# temperature = 0.2

[prompt]
# Шаблон промпта можно менять прямо здесь (или указать `template_file = "~/.autoskills/prompt.md"`).
# Доступные плейсхолдеры: {project}, {source_session}, {existing_skills}, {existing_candidates}, {digest}
template = """
...
"""
```

## Интеграция с агентами (хуки и расписание)

### Хуки на старт сессии
Чтобы агент при запуске напоминал о новых черновиках скилов:

```bash
autoskills hooks install
autoskills hooks status
```

Устанавливаются хуки для найденных агентов (без перезаписи существующих настроек):
- **Antigravity:** `~/.gemini/config/hooks.json` (`autoskills check --format antigravity`)
- **Claude Code:** `~/.claude/settings.json` (`hooks.SessionStart`)
- **Hermes:** `~/.hermes/hooks/autoskills-check.sh`
- **OpenCode:** `~/.config/opencode/plugins/autoskills-check.js`

### Автоматический запуск по расписанию
Укажи `cron` или `interval_minutes` в `[schedule]` и выполни:

```bash
autoskills schedule install
autoskills schedule status
```

На macOS создаётся LaunchAgent (`~/Library/LaunchAgents/com.autoskills.run.plist`), логи пишутся в `~/.autoskills/logs/schedule.log`.

## Структура хранилища (`~/.autoskills`)

```text
~/.autoskills/
├── .git/
├── .gitignore            # игнорирует .lock, state.json, digests/, candidates/, logs/
├── config.toml           # конфиг источников, расписания, харнеса и промпта
├── state.json            # курсоры обработанных сессий и дайджестов
├── digests/              # очищенные выжимки сессий
├── candidates/           # накопленные наблюдения до порога min_occurrences
├── proposals/            # черновики скилов, ожидающие accept/reject
└── projects/             # подтверждённые скилы (коммитятся в Git)
    ├── _global/
    │   └── skills/
    │       └── <slug>/SKILL.md
    └── <project-name>/
        └── skills/
            └── <slug>/SKILL.md
```

## Разработка

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```
