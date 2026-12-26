pub mod git;
pub mod project;

use crate::config::DEFAULT_CONFIG_TOML;
use crate::digest::digest_filename;
use crate::domain::{Digest, Scope, SkillDocument, SkillProposal};
use anyhow::{bail, Context, Result};
use chrono::Utc;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const GITIGNORE_CONTENT: &str = ".lock\nstate.json\nstate.json.tmp\ndigests/\ncandidates/\nlogs/\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObservationOutcome {
    Skipped,
    CandidateRecorded { path: PathBuf, occurrences: usize },
    PromotedToProposal { path: PathBuf, occurrences: usize },
}

pub struct Store {
    home: PathBuf,
}

impl Store {
    pub fn new(home: PathBuf) -> Self {
        Self { home }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn digests_dir(&self) -> PathBuf {
        self.home.join("digests")
    }

    pub fn candidates_dir(&self) -> PathBuf {
        self.home.join("candidates")
    }

    pub fn proposals_dir(&self) -> PathBuf {
        self.home.join("proposals")
    }

    pub fn projects_dir(&self) -> PathBuf {
        self.home.join("projects")
    }

    pub fn global_skills_dir(&self) -> PathBuf {
        self.projects_dir().join("_global").join("skills")
    }

    pub fn project_skills_dir(&self, project: &str) -> PathBuf {
        self.projects_dir().join(project).join("skills")
    }

    pub fn init(&self) -> Result<()> {
        fs::create_dir_all(self.digests_dir())?;
        fs::create_dir_all(self.candidates_dir())?;
        fs::create_dir_all(self.proposals_dir())?;
        fs::create_dir_all(self.global_skills_dir())?;

        let gitignore_path = self.home.join(".gitignore");
        if !gitignore_path.exists() {
            fs::write(&gitignore_path, GITIGNORE_CONTENT)
                .with_context(|| format!("Failed to write {}", gitignore_path.display()))?;
        }

        let config_path = self.home.join("config.toml");
        if !config_path.exists() {
            fs::write(&config_path, DEFAULT_CONFIG_TOML)
                .with_context(|| format!("Failed to write {}", config_path.display()))?;
        }

        git::init_repo(&self.home)?;
        Ok(())
    }

    pub fn save_digest(&self, digest: &Digest) -> Result<String> {
        fs::create_dir_all(self.digests_dir())?;
        let filename = digest_filename(digest);
        let path = self.digests_dir().join(&filename);
        fs::write(&path, &digest.rendered_markdown)
            .with_context(|| format!("Failed to write digest {}", path.display()))?;
        Ok(filename)
    }

    pub fn list_digest_files(&self) -> Result<Vec<PathBuf>> {
        let dir = self.digests_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut files = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("md") {
                files.push(path);
            }
        }
        files.sort();
        Ok(files)
    }

    pub fn record_observation(
        &self,
        proposal: &SkillProposal,
        source_session: &str,
        project_hint: &str,
        min_occurrences: usize,
    ) -> Result<ObservationOutcome> {
        validate_slug(&proposal.slug)?;
        let threshold = min_occurrences.max(1);
        let filename = format!("{}.md", proposal.slug);
        let proposal_path = self.proposals_dir().join(&filename);
        let candidate_path = self.candidates_dir().join(&filename);

        if proposal_path.exists() || self.skill_exists(&proposal.slug, &proposal.scope) {
            return Ok(ObservationOutcome::Skipped);
        }

        if threshold == 1 {
            fs::create_dir_all(self.proposals_dir())?;
            let created_at = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
            let content = render_proposal_markdown(
                proposal,
                source_session,
                &[source_session.to_string()],
                1,
                project_hint,
                &created_at,
            );
            fs::write(&proposal_path, content)
                .with_context(|| format!("Failed to write proposal {}", proposal_path.display()))?;
            return Ok(ObservationOutcome::PromotedToProposal {
                path: proposal_path,
                occurrences: 1,
            });
        }

        fs::create_dir_all(self.candidates_dir())?;

        if candidate_path.exists() {
            let mut existing = read_skill_file(&candidate_path)?;
            if existing.source_sessions.iter().any(|s| s == source_session) {
                return Ok(ObservationOutcome::Skipped);
            }
            existing.source_sessions.push(source_session.to_string());
            existing.occurrences = existing.occurrences.max(1) + 1;

            let mut body = existing.body_markdown.trim_end().to_string();
            let extra_evidence = proposal.evidence.trim();
            if !extra_evidence.is_empty() {
                body.push_str(&format!("\n- ({}) {}", source_session, extra_evidence));
            }
            body.push('\n');
            existing.body_markdown = body;

            let content = render_skill_document(&existing);
            if existing.occurrences >= threshold {
                fs::create_dir_all(self.proposals_dir())?;
                fs::write(&proposal_path, content).with_context(|| {
                    format!("Failed to write proposal {}", proposal_path.display())
                })?;
                let _ = fs::remove_file(&candidate_path);
                return Ok(ObservationOutcome::PromotedToProposal {
                    path: proposal_path,
                    occurrences: existing.occurrences,
                });
            } else {
                fs::write(&candidate_path, content).with_context(|| {
                    format!("Failed to update candidate {}", candidate_path.display())
                })?;
                return Ok(ObservationOutcome::CandidateRecorded {
                    path: candidate_path,
                    occurrences: existing.occurrences,
                });
            }
        }

        let created_at = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let content = render_proposal_markdown(
            proposal,
            source_session,
            &[source_session.to_string()],
            1,
            project_hint,
            &created_at,
        );
        fs::write(&candidate_path, content)
            .with_context(|| format!("Failed to write candidate {}", candidate_path.display()))?;
        Ok(ObservationOutcome::CandidateRecorded {
            path: candidate_path,
            occurrences: 1,
        })
    }

    pub fn save_proposal(
        &self,
        proposal: &SkillProposal,
        source_session: &str,
        project_hint: &str,
    ) -> Result<Option<PathBuf>> {
        match self.record_observation(proposal, source_session, project_hint, 1)? {
            ObservationOutcome::PromotedToProposal { path, .. } => Ok(Some(path)),
            _ => Ok(None),
        }
    }

    pub fn list_candidates(&self) -> Result<Vec<SkillDocument>> {
        read_skill_dir(&self.candidates_dir())
    }

    pub fn existing_candidates_for_prompt(
        &self,
        project_name: &str,
    ) -> Result<Vec<(String, String)>> {
        let all = self.list_candidates()?;
        let filtered = all
            .into_iter()
            .filter(|doc| match &doc.scope {
                Scope::Global => true,
                Scope::Project(p) => p == project_name,
            })
            .map(|doc| (doc.slug, doc.title))
            .collect();
        Ok(filtered)
    }

    fn skill_exists(&self, slug: &str, scope: &Scope) -> bool {
        let flat_name = format!("{}.md", slug);
        match scope {
            Scope::Global => {
                let dir = self.global_skills_dir();
                dir.join(&flat_name).exists() || dir.join(slug).join("SKILL.md").exists()
            }
            Scope::Project(project) => {
                let dir = self.project_skills_dir(project);
                dir.join(&flat_name).exists() || dir.join(slug).join("SKILL.md").exists()
            }
        }
    }

    pub fn list_proposals(&self) -> Result<Vec<SkillDocument>> {
        read_skill_dir(&self.proposals_dir())
    }

    pub fn list_proposals_for_check(&self, project: Option<&str>) -> Result<Vec<SkillDocument>> {
        let all = self.list_proposals()?;
        let filtered = match project {
            Some(proj) => all
                .into_iter()
                .filter(|doc| match &doc.scope {
                    Scope::Global => true,
                    Scope::Project(p) => p == proj,
                })
                .collect(),
            None => all,
        };
        Ok(filtered)
    }

    pub fn list_active_skills(&self) -> Result<Vec<SkillDocument>> {
        let projects_dir = self.projects_dir();
        if !projects_dir.exists() {
            return Ok(Vec::new());
        }

        let mut all = Vec::new();
        let mut entries: Vec<PathBuf> = fs::read_dir(&projects_dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        entries.sort();

        for proj_dir in entries {
            let skills_dir = proj_dir.join("skills");
            if skills_dir.exists() {
                all.extend(read_skill_dir(&skills_dir)?);
            }
        }
        Ok(all)
    }

    pub fn existing_skill_titles(&self, project_name: &str) -> Result<Vec<String>> {
        let mut titles = BTreeSet::new();

        for doc in read_skill_dir(&self.global_skills_dir())? {
            titles.insert(doc.title);
        }
        for doc in read_skill_dir(&self.project_skills_dir(project_name))? {
            titles.insert(doc.title);
        }
        for doc in self.list_proposals_for_check(Some(project_name))? {
            titles.insert(doc.title);
        }

        Ok(titles.into_iter().collect())
    }

    pub fn accept_proposal(&self, slug: &str) -> Result<PathBuf> {
        validate_slug(slug)?;
        let proposal_path = self.proposals_dir().join(format!("{}.md", slug));
        let candidate_path = self.candidates_dir().join(format!("{}.md", slug));
        let source_path = if proposal_path.exists() {
            proposal_path
        } else if candidate_path.exists() {
            candidate_path
        } else {
            bail!(
                "Proposal or candidate `{}` not found in proposals/ or candidates/",
                slug
            );
        };

        let doc = read_skill_file(&source_path)?;
        let base_skills_dir = match &doc.scope {
            Scope::Global => self.global_skills_dir(),
            Scope::Project(project) => self.project_skills_dir(project),
        };
        let target_skill_dir = base_skills_dir.join(slug);
        fs::create_dir_all(&target_skill_dir)?;

        // Write in standard Agent Skill format (`<slug>/SKILL.md`) with `name` + `description`
        // so it is directly compatible with `npx skills` and native agent discovery.
        let target_path = target_skill_dir.join("SKILL.md");
        let rendered = render_skill_document(&doc);
        fs::write(&target_path, rendered)
            .with_context(|| format!("Failed to write {}", target_path.display()))?;
        fs::remove_file(&source_path)
            .with_context(|| format!("Failed to remove {}", source_path.display()))?;

        let rel_target = target_path.strip_prefix(&self.home).unwrap_or(&target_path);
        let commit_msg = format!("feat(skills): add {}", slug);
        git::stage_and_commit(&self.home, &[rel_target], &commit_msg)?;

        Ok(target_path)
    }

    pub fn reject_proposal(&self, slug: &str) -> Result<()> {
        validate_slug(slug)?;
        let proposal_path = self.proposals_dir().join(format!("{}.md", slug));
        let candidate_path = self.candidates_dir().join(format!("{}.md", slug));
        let target = if proposal_path.exists() {
            proposal_path
        } else if candidate_path.exists() {
            candidate_path
        } else {
            bail!(
                "Proposal or candidate `{}` not found in proposals/ or candidates/",
                slug
            );
        };
        fs::remove_file(&target)
            .with_context(|| format!("Failed to delete {}", target.display()))?;
        Ok(())
    }
}

fn validate_slug(slug: &str) -> Result<()> {
    if slug.is_empty()
        || slug.contains('/')
        || slug.contains('\\')
        || slug.contains("..")
        || slug.starts_with('.')
    {
        bail!("Invalid skill slug: `{}`", slug);
    }
    Ok(())
}

pub fn render_proposal_markdown(
    proposal: &SkillProposal,
    source_session: &str,
    source_sessions: &[String],
    occurrences: usize,
    project_hint: &str,
    created_at: &str,
) -> String {
    let project = match &proposal.scope {
        Scope::Project(proj) => Some(proj.clone()),
        Scope::Global => {
            if !project_hint.is_empty() && project_hint != "unknown" {
                Some(project_hint.to_string())
            } else {
                None
            }
        }
    };

    let mut body = String::new();
    body.push_str("## Триггер\n");
    body.push_str(proposal.trigger.trim());
    body.push_str("\n\n## Правило\n");
    body.push_str(proposal.body.trim());
    body.push_str("\n\n## Контекст (почему добавлено)\n");
    body.push_str(&format!(
        "- ({}) {}",
        source_session,
        proposal.evidence.trim()
    ));
    body.push('\n');

    let doc = SkillDocument {
        slug: proposal.slug.clone(),
        scope: proposal.scope.clone(),
        project,
        title: proposal.title.clone(),
        source_session: source_session.to_string(),
        source_sessions: source_sessions.to_vec(),
        occurrences: occurrences.max(1),
        created_at: created_at.to_string(),
        body_markdown: body,
    };
    render_skill_document(&doc)
}

pub fn render_skill_document(doc: &SkillDocument) -> String {
    let mut out = String::new();
    out.push_str("---\n");
    // Standard Agent Skills / `npx skills` frontmatter fields
    out.push_str(&format!("name: {}\n", doc.slug));
    out.push_str(&format!("description: {}\n", yaml_escape_value(&doc.title)));
    // autoskills metadata fields
    out.push_str(&format!("slug: {}\n", doc.slug));
    out.push_str(&format!("scope: {}\n", doc.scope.as_str()));
    if let Some(ref proj) = doc.project {
        if !proj.is_empty() && proj != "unknown" {
            out.push_str(&format!("project: {}\n", proj));
        }
    }
    out.push_str(&format!("title: {}\n", yaml_escape_value(&doc.title)));
    out.push_str(&format!("source_session: {}\n", doc.source_session));
    if !doc.source_sessions.is_empty() {
        out.push_str(&format!(
            "source_sessions: {}\n",
            doc.source_sessions.join(", ")
        ));
    }
    out.push_str(&format!("occurrences: {}\n", doc.occurrences.max(1)));
    out.push_str(&format!("created_at: {}\n", doc.created_at));
    out.push_str("---\n\n");
    out.push_str(doc.body_markdown.trim_start_matches('\n'));
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn yaml_escape_value(val: &str) -> String {
    let single_line = val.replace('\n', " ").trim().to_string();
    if single_line.contains(':')
        || single_line.contains('#')
        || single_line.starts_with('"')
        || single_line.starts_with('\'')
    {
        format!("\"{}\"", single_line.replace('"', "\\\""))
    } else {
        single_line
    }
}

fn read_skill_dir(dir: &Path) -> Result<Vec<SkillDocument>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut docs = Vec::new();
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();

    for path in entries {
        if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("md") {
            docs.push(read_skill_file(&path)?);
        } else if path.is_dir() {
            let skill_md = path.join("SKILL.md");
            if skill_md.is_file() {
                docs.push(read_skill_file(&skill_md)?);
            }
        }
    }
    Ok(docs)
}

pub fn read_skill_file(path: &Path) -> Result<SkillDocument> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("Failed to read skill file {}", path.display()))?;
    let fallback_slug = if path.file_name().and_then(|s| s.to_str()) == Some("SKILL.md") {
        path.parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
    } else {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
    };
    parse_skill_markdown(&raw, fallback_slug)
}

pub fn parse_skill_markdown(raw: &str, fallback_slug: &str) -> Result<SkillDocument> {
    let mut slug = fallback_slug.to_string();
    let mut scope_str = "global".to_string();
    let mut project: Option<String> = None;
    let mut title = String::new();
    let mut source_session = String::new();
    let mut source_sessions: Vec<String> = Vec::new();
    let mut occurrences: usize = 1;
    let mut created_at = String::new();
    let mut body_markdown = raw.to_string();

    if let Some(rest) = raw.strip_prefix("---\n") {
        if let Some(end_idx) = rest.find("\n---\n") {
            let frontmatter = &rest[..end_idx];
            body_markdown = rest[end_idx + 5..].to_string();

            for line in frontmatter.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((key, val)) = line.split_once(':') {
                    let key = key.trim();
                    let val = strip_yaml_value(val);
                    match key {
                        "slug" => {
                            if !val.is_empty() {
                                slug = val;
                            }
                        }
                        "scope" => scope_str = val.to_ascii_lowercase(),
                        "project" => {
                            if !val.is_empty() {
                                project = Some(val);
                            }
                        }
                        "title" => title = val,
                        "source_session" => source_session = val,
                        "source_sessions" => {
                            source_sessions = val
                                .split(',')
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                        }
                        "occurrences" => {
                            if let Ok(n) = val.parse::<usize>() {
                                occurrences = n.max(1);
                            }
                        }
                        "created_at" => created_at = val,
                        _ => {}
                    }
                }
            }
        }
    }

    if source_sessions.is_empty() && !source_session.is_empty() {
        source_sessions.push(source_session.clone());
    }

    let scope = match scope_str.as_str() {
        "project" => Scope::Project(project.clone().unwrap_or_else(|| "unknown".to_string())),
        _ => Scope::Global,
    };

    if title.is_empty() {
        title = slug.clone();
    }

    Ok(SkillDocument {
        slug,
        scope,
        project,
        title,
        source_session,
        source_sessions,
        occurrences,
        created_at,
        body_markdown,
    })
}

fn strip_yaml_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        return trimmed[1..trimmed.len() - 1].replace("\\\"", "\"");
    }
    if trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2 {
        return trimmed[1..trimmed.len() - 1].to_string();
    }
    // Strip inline `# comment` when unquoted
    match trimmed.find(" #") {
        Some(idx) => trimmed[..idx].trim().to_string(),
        None => trimmed.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_store(name: &str) -> Store {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("autoskills_store_{}_{}", name, nanos));
        let store = Store::new(dir);
        store.init().expect("init store");
        // Configure local git identity for commits in test environments
        let _ = Command::new("git")
            .args(["config", "user.name", "Test User"])
            .current_dir(store.home())
            .output();
        let _ = Command::new("git")
            .args(["config", "user.email", "test@example.com"])
            .current_dir(store.home())
            .output();
        store
    }

    #[test]
    fn proposal_save_accept_and_reject_flow() {
        let store = temp_store("flow");

        let global_prop = SkillProposal {
            slug: "use-pnpm-not-npm".to_string(),
            scope: Scope::Global,
            title: "Всегда использовать pnpm вместо npm".to_string(),
            trigger: "При установке пакетов".to_string(),
            body: "Используй pnpm".to_string(),
            evidence: "Дважды остановил npm".to_string(),
        };
        let proj_prop = SkillProposal {
            slug: "prisma-migrations".to_string(),
            scope: Scope::Project("my-app".to_string()),
            title: "Гонять миграции через docker-compose".to_string(),
            trigger: "При миграциях".to_string(),
            body: "docker-compose exec app prisma migrate".to_string(),
            evidence: "Поправка пользователя".to_string(),
        };

        store
            .save_proposal(&global_prop, "claude_code:abc123", "my-app")
            .unwrap();
        store
            .save_proposal(&proj_prop, "claude_code:abc123", "my-app")
            .unwrap();

        let check_other = store.list_proposals_for_check(Some("other-app")).unwrap();
        assert_eq!(check_other.len(), 1);
        assert_eq!(check_other[0].slug, "use-pnpm-not-npm");

        let check_my_app = store.list_proposals_for_check(Some("my-app")).unwrap();
        assert_eq!(check_my_app.len(), 2);

        let accepted_path = store.accept_proposal("use-pnpm-not-npm").unwrap();
        assert!(accepted_path.ends_with("projects/_global/skills/use-pnpm-not-npm/SKILL.md"));
        assert!(accepted_path.exists());

        store.reject_proposal("prisma-migrations").unwrap();
        assert!(store.list_proposals().unwrap().is_empty());

        let active = store.list_active_skills().unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].slug, "use-pnpm-not-npm");

        let _ = fs::remove_dir_all(store.home());
    }

    #[test]
    fn candidate_graduates_to_proposal_after_min_occurrences() {
        let store = temp_store("graduation");
        let prop = SkillProposal {
            slug: "no-code-comments".to_string(),
            scope: Scope::Global,
            title: "Не писать комментарии в коде".to_string(),
            trigger: "При написании кода".to_string(),
            body: "Не добавляй лишние комментарии.".to_string(),
            evidence: "Поправка в сессии 1".to_string(),
        };

        // 1st session -> candidate (1/2), NOT in proposals/
        let res1 = store
            .record_observation(&prop, "codex:s1", "app1", 2)
            .unwrap();
        assert!(matches!(
            res1,
            ObservationOutcome::CandidateRecorded { occurrences: 1, .. }
        ));
        assert!(store.list_proposals().unwrap().is_empty());
        assert_eq!(store.list_candidates().unwrap().len(), 1);

        // Same session again -> skipped (no double counting)
        let res_dup = store
            .record_observation(&prop, "codex:s1", "app1", 2)
            .unwrap();
        assert_eq!(res_dup, ObservationOutcome::Skipped);
        assert!(store.list_proposals().unwrap().is_empty());

        // 2nd distinct session -> promoted to proposals/ (2/2)
        let mut prop2 = prop.clone();
        prop2.evidence = "Поправка в сессии 2".to_string();
        let res2 = store
            .record_observation(&prop2, "codex:s2", "app2", 2)
            .unwrap();
        assert!(matches!(
            res2,
            ObservationOutcome::PromotedToProposal { occurrences: 2, .. }
        ));
        assert!(store.list_candidates().unwrap().is_empty());
        let proposals = store.list_proposals().unwrap();
        assert_eq!(proposals.len(), 1);
        assert_eq!(proposals[0].occurrences, 2);
        assert_eq!(proposals[0].source_sessions.len(), 2);
        assert!(proposals[0].body_markdown.contains("Поправка в сессии 1"));
        assert!(proposals[0].body_markdown.contains("Поправка в сессии 2"));

        let _ = fs::remove_dir_all(store.home());
    }
}
