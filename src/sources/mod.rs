pub mod antigravity;
pub mod claude_code;
pub mod codex;
pub mod hermes;
pub mod opencode;
pub mod sqlite;

use crate::config::Config;
use crate::domain::Session;
use crate::state::State;
use anyhow::Result;

pub trait LogSource {
    fn name(&self) -> &'static str;
    fn scan(&self, state: &State) -> Result<Vec<Session>>;
}

pub fn build_sources(config: &Config) -> Vec<Box<dyn LogSource>> {
    let mut sources: Vec<Box<dyn LogSource>> = Vec::new();
    if let Some(dir) = config.claude_code_dir() {
        sources.push(Box::new(claude_code::ClaudeCodeSource::new(dir)));
    }
    if let Some(dir) = config.codex_dir() {
        sources.push(Box::new(codex::CodexSource::new(dir)));
    }
    if let Some(db) = config.opencode_db() {
        sources.push(Box::new(opencode::OpenCodeSource::new(db)));
    }
    if let Some(dir) = config.antigravity_dir() {
        sources.push(Box::new(antigravity::AntigravitySource::new(dir)));
    }
    if let Some(db) = config.hermes_db() {
        sources.push(Box::new(hermes::HermesSource::new(db)));
    }
    sources
}
