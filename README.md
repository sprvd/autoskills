# autoskills

A local-first Rust CLI that analyzes completed coding-agent sessions, spots recurring user corrections and preferences, and distills them into reusable **global** and **project-scoped** skills (`SKILL.md`).

## Why autoskills

- **Out-of-band & zero-MCP:** Reads local session logs after the fact—no real-time middleware, no MCP server, and no background daemon.
- **No context bloat:** One-off corrections stay in `candidates/` and only graduate to `proposals/` once the same pattern recurs across distinct sessions (`min_occurrences`, default `2`).
- **Token-efficient by design:** Idle filtering, minimum turn filtering, and stripping of raw `tool_result` / `thinking` blocks all happen deterministically in Rust before any model is called.
- **BYO-Harness + OpenAI-compatible API:** Pipe cleaned digests into any CLI command (`agy`, `claude`, `codex`, `ollama`, or a custom `stdin`/`stdout` script) or point directly at any OpenAI-compatible `/v1/chat/completions` endpoint (OpenAI, OpenRouter, LM Studio, Ollama `/v1`, vLLM, etc.).
- **Git-first & `SKILL.md` standard:** Accepted skills live in a local Git repository at `~/.autoskills` using the `<slug>/SKILL.md` layout—natively discoverable by coding agents and directly compatible with `npx skills`.

## Supported Log Sources

| Agent | `[sources]` key | Default path |
| --- | --- | --- |
| **Claude Code** | `claude_code` | `~/.claude/projects` |
| **Codex** | `codex` | `~/.codex/sessions` |
| **OpenCode** | `opencode` | `~/.local/share/opencode/opencode.db` |
| **Antigravity (`agy`)** | `antigravity` | `~/.gemini/antigravity-cli/brain` |
| **Hermes** | `hermes` | `~/.hermes/state.db` |

*(Set any source to `""` in `config.toml` to disable it.)*

## Installation

### Quick Install (macOS & Linux)

Downloads a prebuilt binary for your platform (`macOS arm64/x86_64`, `Linux x86_64/arm64`), verifies its SHA-256 checksum, and installs it to `~/.local/bin/autoskills`:

```bash
curl -fsSL https://raw.githubusercontent.com/sprvd/autoskills/main/install.sh | sh
```

Optional environment variables:
- `AUTOSKILLS_VERSION=v0.1.0` — install a specific release tag (defaults to `latest`)
- `AUTOSKILLS_INSTALL_DIR=/usr/local/bin` — override install directory (defaults to `~/.local/bin`)

### Build from Source

Requires Rust (edition 2021+):

```bash
cargo install --git https://github.com/sprvd/autoskills.git
```

Or from a local clone:

```bash
git clone https://github.com/sprvd/autoskills.git
cd autoskills
cargo install --path .
```

## Quick Start

```bash
# 1. Initialize ~/.autoskills (Git repo, .gitignore, config.toml)
autoskills init

# 2. Preview eligible completed sessions without writing files or calling a model
autoskills scan --dry-run

# 3. Configure [harness] in ~/.autoskills/config.toml, then run the full pipeline
autoskills run

# 4. Inspect ready proposals, accumulating candidates, and active skills
autoskills list

# 5. Accept (commits to Git) or reject proposals
autoskills accept <slug>
autoskills reject <slug>

# 6. Sync accepted skills to your coding agents
autoskills sync            # symlinks into ~/.agents/skills, ~/.codex/skills, ~/.gemini/config/skills, etc.
# or via npx skills:
autoskills sync --via-npx
```

## CLI Reference

| Command | Description |
| --- | --- |
| `autoskills init` | Creates `~/.autoskills`, initializes Git, writes `.gitignore` and a template `config.toml`. |
| `autoskills scan [--dry-run]` | Scans configured log sources, filters completed sessions, and writes cleaned digests to `digests/`. |
| `autoskills digest [--dry-run]` | Runs unprocessed digests through the harness and updates `candidates/` and `proposals/`. |
| `autoskills run [--dry-run]` | Full pipeline: `scan` → `digest` → atomic `state.json` update. |
| `autoskills list` | Lists ready proposals (`proposals/`), accumulating candidates (`candidates/` with `N/M` progress), and active skills (`projects/`). |
| `autoskills check [--project <name>] [--format text\|antigravity]` | Checks for pending proposals (`_global` + optional project). Silent (`exit 0`) when empty. |
| `autoskills accept <slug>` | Promotes a proposal or candidate to `projects/<scope>/skills/<slug>/SKILL.md` and creates a Git commit. |
| `autoskills reject <slug>` | Deletes a proposal or candidate. |
| `autoskills sync [--via-npx] [--project <name>] [--target <dir>]` | Syncs accepted skills to agent skill directories via symlinks or `npx skills`. |
| `autoskills hooks install\|uninstall\|status` | Installs, removes, or inspects `SessionStart` hooks across supported agents. |
| `autoskills schedule install\|uninstall\|status` | Manages scheduled runs via macOS `launchd` or Linux `crontab`. |

## Configuration (`~/.autoskills/config.toml`)

Override the store location with `AUTOSKILLS_HOME` if needed.

```toml
[general]
idle_minutes = 15          # session is considered complete after N minutes of inactivity
min_user_messages = 3      # skip short sessions
max_digest_chars = 12000   # hard character cap on digests sent to the harness
min_occurrences = 2        # distinct sessions required before promoting to proposals/

[sources]
claude_code = "~/.claude/projects"
codex = "~/.codex/sessions"
opencode = "~/.local/share/opencode/opencode.db"
antigravity = "~/.gemini/antigravity-cli/brain"
hermes = "~/.hermes/state.db"

[schedule]
# Set a 5-field cron expression OR interval_minutes, then run `autoskills schedule install`
cron = "0 21 * * *"
# interval_minutes = 60

[harness]
# Option 1: CLI command (reads prompt from stdin, writes response to stdout)
mode = "command"
command = "ollama run qwen2.5-coder:14b"
# Other examples:
# command = 'agy --model gemini-4-hydrogen-low --disable-slash-commands -p "$(cat)"'
# command = "claude -p --model haiku"
# command = "codex exec -"
timeout_seconds = 120

# Option 2: OpenAI-compatible API (/v1/chat/completions)
# mode = "openai"
# api_base = "http://localhost:1234/v1" # OpenAI, OpenRouter, LM Studio, Ollama /v1, vLLM
# model = "qwen2.5-coder-14b"
# api_key_env = "OPENAI_API_KEY"
# api_key = ""                          # optional (leave empty for local servers)
# temperature = 0.2

[prompt]
# Customize the extraction prompt inline or via `template_file = "~/.autoskills/prompt.md"`.
# Placeholders: {project}, {source_session}, {existing_skills}, {existing_candidates}, {digest}
template = """
...
"""
```

## Agent Integration

### SessionStart Hooks

Install startup hooks so your coding agents notify you whenever new skill proposals are ready for review:

```bash
autoskills hooks install
autoskills hooks status
```

Hooks are merged non-destructively into existing agent configs:
- **Antigravity:** `~/.gemini/config/hooks.json` (`autoskills check --format antigravity`)
- **Claude Code:** `~/.claude/settings.json` (`hooks.SessionStart`)
- **Hermes:** `~/.hermes/hooks/autoskills-check.sh`
- **OpenCode:** `~/.config/opencode/plugins/autoskills-check.js`

### Scheduled Runs

Configure `cron` or `interval_minutes` under `[schedule]` in `config.toml`, then run:

```bash
autoskills schedule install
autoskills schedule status
```

On macOS, this installs a LaunchAgent (`~/Library/LaunchAgents/com.autoskills.run.plist`) with logs written to `~/.autoskills/logs/schedule.log`. On Linux, it manages a tagged `crontab` entry.

## Storage Layout (`~/.autoskills`)

```text
~/.autoskills/
├── .git/
├── .gitignore            # ignores .lock, state.json, digests/, candidates/, logs/
├── config.toml           # sources, schedule, harness, and prompt configuration
├── state.json            # cursors for processed sessions and digests
├── digests/              # cleaned session summaries
├── candidates/           # staged observations below min_occurrences
├── proposals/            # ready-to-review skill drafts
└── projects/             # accepted skills (committed to Git)
    ├── _global/
    │   └── skills/
    │       └── <slug>/SKILL.md
    └── <project-name>/
        └── skills/
            └── <slug>/SKILL.md
```

## Development

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```
