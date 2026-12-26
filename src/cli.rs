use crate::config::{autoskills_home, Config};
use crate::digest::{build_digest, load_digest_from_path};
use crate::domain::{Digest, Scope};
use crate::harness::prompt::{build_prompt, parse_proposals};
use crate::harness::{build_harness, Harness};
use crate::hooks;
use crate::lock::FileLock;
use crate::schedule;
use crate::sources::build_sources;
use crate::state::State;
use crate::store::project::{sync_global_skills, sync_project_skills};
use crate::store::{ObservationOutcome, Store};
use anyhow::Result;
use chrono::Utc;
use clap::{Parser, Subcommand, ValueEnum};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Debug, Parser)]
#[command(
    name = "autoskills",
    version,
    about = "Passive local CLI that extracts reusable coding-agent skills from completed sessions"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Initialize ~/.autoskills storage, git repo, .gitignore, and config.toml
    Init,
    /// Scan log sources, filter completed sessions, and build digests
    Scan {
        /// Print generated digests to stdout without writing files or state
        #[arg(long)]
        dry_run: bool,
    },
    /// Run unprocessed digests through the configured harness and save proposals
    Digest {
        /// Print final prompts to stdout without calling the harness
        #[arg(long)]
        dry_run: bool,
    },
    /// Full pipeline: scan -> digest -> update state.json
    Run {
        /// Dry-run mode: print digests and prompts without writing or calling harness
        #[arg(long)]
        dry_run: bool,
    },
    /// Check for pending skill proposals (designed for agent startup hooks)
    Check {
        /// Optional project name to include project-scoped proposals
        #[arg(long)]
        project: Option<String>,
        /// Output format: plain text (default) or Antigravity SessionStart JSON
        #[arg(long, value_enum, default_value_t = CheckFormat::Text)]
        format: CheckFormat,
    },
    /// List pending proposals and active skills
    List,
    /// Accept a proposal, move it to projects/, and commit to git
    Accept {
        /// Slug of the proposal to accept
        slug: String,
    },
    /// Reject and delete a proposal
    Reject {
        /// Slug of the proposal to reject
        slug: String,
    },
    /// Manage automatic periodic runs (macOS launchd / Linux crontab)
    Schedule {
        #[command(subcommand)]
        action: ScheduleAction,
    },
    /// Sync accepted skills (`<slug>/SKILL.md`) to agent skill directories or via `npx skills`
    Sync {
        /// Use `npx skills add ~/.autoskills/projects/_global --global --yes` instead of symlinks
        #[arg(long)]
        via_npx: bool,
        /// Optional project name to sync project-scoped skills into --target
        #[arg(long)]
        project: Option<String>,
        /// Target project root directory (defaults to current working directory when --project is set)
        #[arg(long)]
        target: Option<PathBuf>,
    },
    /// Install/uninstall/check SessionStart hooks across supported coding agents
    Hooks {
        #[command(subcommand)]
        action: HooksAction,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CheckFormat {
    Text,
    Antigravity,
}

#[derive(Debug, Subcommand)]
pub enum HooksAction {
    /// Install SessionStart hooks into detected agents (Antigravity, Claude Code, Hermes, OpenCode)
    Install,
    /// Remove autoskills hooks from all agents
    Uninstall,
    /// Show hook installation status for each agent
    Status,
}

#[derive(Debug, Subcommand)]
pub enum ScheduleAction {
    /// Install/update automatic schedule from [schedule] in config.toml
    Install,
    /// Remove installed automatic schedule
    Uninstall,
    /// Show configured schedule and installation status
    Status,
}

pub fn execute(cli: Cli) -> Result<()> {
    let home = autoskills_home()?;
    let store = Store::new(home.clone());

    match cli.command {
        Commands::Init => {
            store.init()?;
            println!("Initialized autoskills store at {}", home.display());
            Ok(())
        }
        Commands::Scan { dry_run } => {
            let config = Config::load(&home)?;
            let _lock = FileLock::acquire(&home)?;
            let mut state = State::load(&home)?;
            let digests = run_scan(&store, &config, &mut state, dry_run)?;
            if dry_run {
                if digests.is_empty() {
                    println!("No eligible completed sessions found.");
                } else {
                    for digest in &digests {
                        println!(
                            "=== Digest: {} (project: {}) ===",
                            digest.source_session(),
                            digest.project_name
                        );
                        println!("{}", digest.rendered_markdown);
                    }
                }
            } else {
                state.save(&home)?;
                println!("Scan complete: {} new digest(s) created.", digests.len());
            }
            Ok(())
        }
        Commands::Digest { dry_run } => {
            let config = Config::load(&home)?;
            let _lock = FileLock::acquire(&home)?;
            let mut state = State::load(&home)?;
            let prompt_tpl = config.prompt.resolve_template()?;
            let harness = if dry_run {
                None
            } else {
                Some(build_harness(&config.harness)?)
            };
            let summary = run_digest_from_disk(
                &store,
                harness.as_deref(),
                &prompt_tpl,
                config.general.min_occurrences,
                &mut state,
                dry_run,
            )?;
            if !dry_run {
                state.save(&home)?;
                println!(
                    "Digest complete: {} proposal(s) ready, {} candidate(s) accumulated (threshold: {}).",
                    summary.proposals_promoted,
                    summary.candidates_recorded,
                    config.general.min_occurrences.max(1)
                );
            }
            Ok(())
        }
        Commands::Run { dry_run } => {
            let config = Config::load(&home)?;
            let _lock = FileLock::acquire(&home)?;
            let mut state = State::load(&home)?;
            let prompt_tpl = config.prompt.resolve_template()?;

            let scanned = run_scan(&store, &config, &mut state, dry_run)?;
            if dry_run {
                for digest in &scanned {
                    let titles = store.existing_skill_titles(&digest.project_name)?;
                    let candidates = store.existing_candidates_for_prompt(&digest.project_name)?;
                    let prompt = build_prompt(digest, &titles, &candidates, &prompt_tpl);
                    println!(
                        "=== Prompt for {} (project: {}) ===",
                        digest.source_session(),
                        digest.project_name
                    );
                    println!("{}", prompt);
                }
                let _ = run_digest_from_disk(
                    &store,
                    None,
                    &prompt_tpl,
                    config.general.min_occurrences,
                    &mut state,
                    true,
                )?;
                return Ok(());
            }

            // Persist scan progress before calling external harness
            state.save(&home)?;

            let harness = build_harness(&config.harness)?;
            let summary = run_digest_from_disk(
                &store,
                Some(harness.as_ref()),
                &prompt_tpl,
                config.general.min_occurrences,
                &mut state,
                false,
            )?;
            state.save(&home)?;
            println!(
                "Run complete: {} digest(s) created, {} proposal(s) ready, {} candidate(s) accumulated (threshold: {}).",
                scanned.len(),
                summary.proposals_promoted,
                summary.candidates_recorded,
                config.general.min_occurrences.max(1)
            );
            Ok(())
        }
        Commands::Check { project, format } => {
            let resolved_project = match (project, format) {
                (Some(p), _) => Some(p),
                (None, CheckFormat::Antigravity) => read_project_from_antigravity_stdin(),
                (None, CheckFormat::Text) => None,
            };

            if !home.exists() {
                if matches!(format, CheckFormat::Antigravity) {
                    println!("{{}}");
                }
                return Ok(());
            }

            let proposals = store.list_proposals_for_check(resolved_project.as_deref())?;
            if proposals.is_empty() {
                if matches!(format, CheckFormat::Antigravity) {
                    println!("{{}}");
                }
                return Ok(());
            }

            let mut lines = Vec::new();
            lines.push(format!(
                "[autoskills] Есть новые черновики скилов ({}):",
                proposals.len()
            ));
            for doc in &proposals {
                let scope_label = match &doc.scope {
                    Scope::Global => "global".to_string(),
                    Scope::Project(p) => format!("project: {}", p),
                };
                lines.push(format!("- {} ({}): {}", doc.slug, scope_label, doc.title));
            }
            lines.push(
                "Предложи пользователю принять их (`autoskills accept <slug>`) или отклонить (`autoskills reject <slug>`)."
                    .to_string(),
            );
            let message = lines.join("\n");

            match format {
                CheckFormat::Text => println!("{}", message),
                CheckFormat::Antigravity => {
                    let payload = json!({
                        "injectSteps": [
                            {
                                "systemMessage": {
                                    "systemMessage": message
                                }
                            }
                        ]
                    });
                    println!("{}", serde_json::to_string(&payload)?);
                }
            }
            Ok(())
        }
        Commands::List => {
            let threshold = Config::load(&home)
                .map(|c| c.general.min_occurrences.max(1))
                .unwrap_or(2);
            let proposals = store.list_proposals()?;
            let candidates = store.list_candidates()?;
            let active = store.list_active_skills()?;

            println!("Черновики (proposals/):");
            if proposals.is_empty() {
                println!("  (пусто)");
            } else {
                for doc in &proposals {
                    let scope_label = match &doc.scope {
                        Scope::Global => "global".to_string(),
                        Scope::Project(p) => format!("project: {}", p),
                    };
                    println!(
                        "  - {} ({}, {}x): {}",
                        doc.slug, scope_label, doc.occurrences, doc.title
                    );
                }
            }

            println!("\nКандидаты (candidates/, порог: {}):", threshold);
            if candidates.is_empty() {
                println!("  (пусто)");
            } else {
                for doc in &candidates {
                    let scope_label = match &doc.scope {
                        Scope::Global => "global".to_string(),
                        Scope::Project(p) => format!("project: {}", p),
                    };
                    println!(
                        "  - {} ({}, {}/{}): {}",
                        doc.slug, scope_label, doc.occurrences, threshold, doc.title
                    );
                }
            }

            println!("\nАктивные скилы (projects/):");
            if active.is_empty() {
                println!("  (пусто)");
            } else {
                for doc in &active {
                    let scope_label = match &doc.scope {
                        Scope::Global => "global".to_string(),
                        Scope::Project(p) => format!("project: {}", p),
                    };
                    println!("  - {} ({}): {}", doc.slug, scope_label, doc.title);
                }
            }
            Ok(())
        }
        Commands::Accept { slug } => {
            let target = store.accept_proposal(&slug)?;
            println!("Accepted `{}` -> {}", slug, target.display());
            Ok(())
        }
        Commands::Reject { slug } => {
            store.reject_proposal(&slug)?;
            println!("Rejected `{}`", slug);
            Ok(())
        }
        Commands::Schedule { action } => match action {
            ScheduleAction::Install => {
                let config = Config::load(&home)?;
                let msg = schedule::install(&home, &config.schedule)?;
                println!("{}", msg);
                Ok(())
            }
            ScheduleAction::Uninstall => {
                let msg = schedule::uninstall()?;
                println!("{}", msg);
                Ok(())
            }
            ScheduleAction::Status => {
                let config = Config::load(&home)?;
                let msg = schedule::status(&config.schedule)?;
                println!("{}", msg);
                Ok(())
            }
        },
        Commands::Sync {
            via_npx,
            project,
            target,
        } => {
            let report = sync_global_skills(&home, via_npx)?;
            for line in report {
                println!("{}", line);
            }
            if let Some(proj_name) = project {
                let target_root = match target {
                    Some(t) => t,
                    None => std::env::current_dir()?,
                };
                let created = sync_project_skills(&home, &proj_name, &target_root)?;
                println!(
                    "Project `{}` -> {}: {} new link(s)",
                    proj_name,
                    target_root.join(".agents").join("skills").display(),
                    created.len()
                );
            }
            Ok(())
        }
        Commands::Hooks { action } => match action {
            HooksAction::Install => {
                for line in hooks::install_all()? {
                    println!("{}", line);
                }
                Ok(())
            }
            HooksAction::Uninstall => {
                for line in hooks::uninstall_all()? {
                    println!("{}", line);
                }
                Ok(())
            }
            HooksAction::Status => {
                for line in hooks::status_all()? {
                    println!("{}", line);
                }
                Ok(())
            }
        },
    }
}

fn read_project_from_antigravity_stdin() -> Option<String> {
    let mut buf = String::new();
    std::io::stdin().read_to_string(&mut buf).ok()?;
    let val: Value = serde_json::from_str(buf.trim()).ok()?;
    let cwd = val
        .get("cwd")
        .and_then(|v| v.as_str())
        .or_else(|| {
            val.get("workspacePaths")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_str())
        })?;
    Path::new(cwd)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

pub fn run_scan(
    store: &Store,
    config: &Config,
    state: &mut State,
    dry_run: bool,
) -> Result<Vec<Digest>> {
    let sources = build_sources(config);
    let now_ts = Utc::now().timestamp();
    let mut created_digests = Vec::new();

    for source in sources {
        let sessions = source.scan(state)?;
        for session in sessions {
            let Some(digest) = build_digest(&session, &config.general, now_ts) else {
                // If session is still active (idle_minutes not elapsed), do NOT mark as processed yet.
                // If session is old enough but has too few user messages, mark as scanned with no digest.
                let idle_secs = (config.general.idle_minutes as i64).saturating_mul(60);
                if !dry_run && now_ts.saturating_sub(session.last_activity) >= idle_secs {
                    state.mark_session_scanned(session.source_key(), session.last_activity, None);
                }
                continue;
            };

            if !dry_run {
                let filename = store.save_digest(&digest)?;
                state.mark_session_scanned(
                    session.source_key(),
                    session.last_activity,
                    Some(filename),
                );
            }
            created_digests.push(digest);
        }
    }

    Ok(created_digests)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DigestRunSummary {
    pub proposals_promoted: usize,
    pub candidates_recorded: usize,
}

pub fn run_digest_from_disk(
    store: &Store,
    harness: Option<&dyn Harness>,
    prompt_template: &str,
    min_occurrences: usize,
    state: &mut State,
    dry_run: bool,
) -> Result<DigestRunSummary> {
    let files = store.list_digest_files()?;
    let mut summary = DigestRunSummary::default();

    for path in files {
        let Some(filename) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if state.is_digest_processed(filename) {
            continue;
        }

        let digest = load_digest_from_path(&path)?;
        let existing_titles = store.existing_skill_titles(&digest.project_name)?;
        let existing_candidates = store.existing_candidates_for_prompt(&digest.project_name)?;
        let prompt = build_prompt(
            &digest,
            &existing_titles,
            &existing_candidates,
            prompt_template,
        );

        if dry_run {
            println!("=== Prompt for {} ===", filename);
            println!("{}", prompt);
            continue;
        }

        let harness = harness.ok_or_else(|| anyhow::anyhow!("Harness is required for non-dry-run digest"))?;
        let raw_response = harness.run(&prompt)?;
        let proposals = parse_proposals(&raw_response, &digest.project_name)?;
        for proposal in &proposals {
            match store.record_observation(
                proposal,
                &digest.source_session(),
                &digest.project_name,
                min_occurrences,
            )? {
                ObservationOutcome::PromotedToProposal { .. } => {
                    summary.proposals_promoted += 1;
                }
                ObservationOutcome::CandidateRecorded { .. } => {
                    summary.candidates_recorded += 1;
                }
                ObservationOutcome::Skipped => {}
            }
        }
        state.mark_digest_processed(filename.to_string());
    }

    Ok(summary)
}
