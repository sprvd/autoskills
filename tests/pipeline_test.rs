use autoskills::cli::{run_digest_from_disk, run_scan};
use autoskills::config::Config;
use autoskills::domain::Scope;
use autoskills::harness::Harness;
use autoskills::state::State;
use autoskills::store::Store;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct StaticHarness(String);

impl Harness for StaticHarness {
    fn run(&self, _prompt: &str) -> anyhow::Result<String> {
        Ok(self.0.clone())
    }
}

fn temp_root(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("autoskills_e2e_{}_{}", name, nanos));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn full_pipeline_scan_digest_accept_reject() {
    let root = temp_root("full");
    let store_dir = root.join("store");
    let claude_dir = root.join("claude_projects").join("-Users-dev-my-app");
    fs::create_dir_all(&claude_dir).unwrap();

    // Completed session (timestamp well in the past, 3 user messages)
    let jsonl = r#"
{"type":"user","sessionId":"sess-e2e","cwd":"/Users/dev/my-app","timestamp":"2026-01-01T10:00:00Z","message":{"role":"user","content":"Add prisma migration"}}
{"type":"assistant","sessionId":"sess-e2e","cwd":"/Users/dev/my-app","timestamp":"2026-01-01T10:00:10Z","message":{"role":"assistant","content":[{"type":"text","text":"Running npm run migrate"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"npm run migrate"}}]}}
{"type":"user","sessionId":"sess-e2e","cwd":"/Users/dev/my-app","timestamp":"2026-01-01T10:00:20Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"SENSITIVE_RAW_STDOUT_DO_NOT_INCLUDE"}]}}
{"type":"user","sessionId":"sess-e2e","cwd":"/Users/dev/my-app","timestamp":"2026-01-01T10:00:30Z","message":{"role":"user","content":"Never use npm, always use pnpm!"}}
{"type":"assistant","sessionId":"sess-e2e","cwd":"/Users/dev/my-app","timestamp":"2026-01-01T10:00:40Z","message":{"role":"assistant","content":[{"type":"text","text":"Understood, switching to pnpm."}]}}
{"type":"user","sessionId":"sess-e2e","cwd":"/Users/dev/my-app","timestamp":"2026-01-01T10:00:50Z","message":{"role":"user","content":"Also always run prisma migrations inside docker-compose."}}
{"type":"assistant","sessionId":"sess-e2e","cwd":"/Users/dev/my-app","timestamp":"2026-01-01T10:01:00Z","message":{"role":"assistant","content":[{"type":"text","text":"Will do."}]}}
"#;
    fs::write(claude_dir.join("sess-e2e.jsonl"), jsonl).unwrap();

    let store = Store::new(store_dir.clone());
    store.init().expect("init should succeed");

    // Configure git identity in temp store repo
    let _ = Command::new("git")
        .args(["config", "user.name", "AutoSkills Test"])
        .current_dir(&store_dir)
        .output();
    let _ = Command::new("git")
        .args(["config", "user.email", "test@autoskills.local"])
        .current_dir(&store_dir)
        .output();

    let mut config = Config::default();
    config.sources.claude_code = Some(root.join("claude_projects").to_string_lossy().to_string());
    config.sources.codex = None;
    config.sources.opencode = None;
    config.sources.antigravity = None;
    config.sources.hermes = None;

    let mut state = State::load(&store_dir).unwrap();
    let digests = run_scan(&store, &config, &mut state, false).unwrap();
    assert_eq!(digests.len(), 1);
    assert!(
        !digests[0]
            .rendered_markdown
            .contains("SENSITIVE_RAW_STDOUT_DO_NOT_INCLUDE"),
        "raw tool_result must never appear in digest"
    );
    assert!(digests[0]
        .rendered_markdown
        .contains("[Tool: Bash npm run migrate -> error]"));

    // Second scan should find nothing new
    let digests_again = run_scan(&store, &config, &mut state, false).unwrap();
    assert!(digests_again.is_empty());

    let harness = StaticHarness(
        r#"Here are the extracted rules:
```json
[
  {
    "slug": "use-pnpm-not-npm",
    "scope": "global",
    "title": "Всегда использовать pnpm вместо npm",
    "trigger": "При установке пакетов или запуске скриптов",
    "body": "Всегда используй pnpm вместо npm.",
    "evidence": "Пользователь остановил npm run"
  },
  {
    "slug": "prisma-migrations",
    "scope": "project",
    "title": "Гонять миграции через docker-compose",
    "trigger": "При изменении схемы Prisma",
    "body": "Запускай миграции внутри docker-compose.",
    "evidence": "Пользователь указал запускать миграции в docker-compose"
  }
]
```"#
            .to_string(),
    );

    let summary = run_digest_from_disk(
        &store,
        Some(&harness),
        autoskills::config::DEFAULT_PROMPT_TEMPLATE,
        1,
        &mut state,
        false,
    )
    .unwrap();
    assert_eq!(summary.proposals_promoted, 2);
    state.save(&store_dir).unwrap();

    // Check proposals
    let for_my_app = store.list_proposals_for_check(Some("my-app")).unwrap();
    assert_eq!(for_my_app.len(), 2);
    let for_other = store.list_proposals_for_check(Some("other-app")).unwrap();
    assert_eq!(for_other.len(), 1);
    assert_eq!(for_other[0].scope, Scope::Global);

    // Accept global proposal -> git commit
    let accepted = store.accept_proposal("use-pnpm-not-npm").unwrap();
    assert!(accepted.exists());
    let log_out = Command::new("git")
        .args(["log", "-1", "--pretty=%s"])
        .current_dir(&store_dir)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&log_out.stdout).trim(),
        "feat(skills): add use-pnpm-not-npm"
    );

    // Reject project proposal
    store.reject_proposal("prisma-migrations").unwrap();
    assert!(store.list_proposals().unwrap().is_empty());

    // Existing titles should now include the accepted global skill
    let titles = store.existing_skill_titles("my-app").unwrap();
    assert!(titles.contains(&"Всегда использовать pnpm вместо npm".to_string()));

    let _ = fs::remove_dir_all(&root);
}
