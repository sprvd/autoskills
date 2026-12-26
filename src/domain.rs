use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub source: String,
    pub project_path: PathBuf,
    pub last_activity: i64,
    pub turns: Vec<Turn>,
}

impl Session {
    pub fn source_key(&self) -> String {
        format!("{}:{}", self.source, self.id)
    }

    pub fn project_name(&self) -> String {
        self.project_path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Turn {
    User { text: String },
    Assistant { text: String },
    ToolCall { name: String, summary: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Digest {
    pub session_id: String,
    pub source: String,
    pub project_name: String,
    pub last_activity: i64,
    pub rendered_markdown: String,
}

impl Digest {
    pub fn source_session(&self) -> String {
        format!("{}:{}", self.source, self.session_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Global,
    Project(String),
}

impl Scope {
    pub fn as_str(&self) -> &'static str {
        match self {
            Scope::Global => "global",
            Scope::Project(_) => "project",
        }
    }

    pub fn project(&self) -> Option<&str> {
        match self {
            Scope::Global => None,
            Scope::Project(name) => Some(name.as_str()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillProposal {
    pub slug: String,
    pub scope: Scope,
    pub title: String,
    pub trigger: String,
    pub body: String,
    pub evidence: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDocument {
    pub slug: String,
    pub scope: Scope,
    pub project: Option<String>,
    pub title: String,
    pub source_session: String,
    pub source_sessions: Vec<String>,
    pub occurrences: usize,
    pub created_at: String,
    pub body_markdown: String,
}
