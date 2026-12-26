use crate::domain::{Digest, Scope, SkillProposal};
use anyhow::{bail, Result};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct RawProposal {
    slug: String,
    scope: String,
    title: String,
    #[serde(default)]
    trigger: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    evidence: String,
}

pub fn build_prompt(
    digest: &Digest,
    existing_titles: &[String],
    existing_candidates: &[(String, String)],
    template: &str,
) -> String {
    let existing_block = if existing_titles.is_empty() {
        "- (нет существующих скилов)".to_string()
    } else {
        existing_titles
            .iter()
            .map(|t| format!("- {}", t))
            .collect::<Vec<_>>()
            .join("\n")
    };

    let candidates_block = if existing_candidates.is_empty() {
        "- (нет накопленных кандидатов)".to_string()
    } else {
        existing_candidates
            .iter()
            .map(|(slug, title)| format!("- `{}`: {}", slug, title))
            .collect::<Vec<_>>()
            .join("\n")
    };

    template
        .replace("{project}", &digest.project_name)
        .replace("{source_session}", &digest.source_session())
        .replace("{existing_skills}", &existing_block)
        .replace("{existing_candidates}", &candidates_block)
        .replace("{digest}", &digest.rendered_markdown)
}

pub fn parse_proposals(raw: &str, project_name: &str) -> Result<Vec<SkillProposal>> {
    let parsed: Vec<RawProposal> = extract_json_array(raw)?;

    let mut proposals = Vec::new();
    for item in parsed {
        let slug = sanitize_slug(&item.slug);
        let title = item.title.trim().to_string();
        if slug.is_empty() || title.is_empty() {
            continue;
        }
        let scope = match item.scope.trim().to_ascii_lowercase().as_str() {
            "global" => Scope::Global,
            _ => Scope::Project(project_name.to_string()),
        };
        proposals.push(SkillProposal {
            slug,
            scope,
            title,
            trigger: item.trigger.trim().to_string(),
            body: item.body.trim().to_string(),
            evidence: item.evidence.trim().to_string(),
        });
    }

    Ok(proposals)
}

fn extract_json_array(raw: &str) -> Result<Vec<RawProposal>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    // 1. Direct parse
    if let Ok(list) = serde_json::from_str::<Vec<RawProposal>>(trimmed) {
        return Ok(list);
    }

    // 2. Markdown code fence extraction (```json ... ``` or ``` ... ```)
    for block in extract_fenced_blocks(trimmed) {
        if let Ok(list) = serde_json::from_str::<Vec<RawProposal>>(block.trim()) {
            return Ok(list);
        }
    }

    // 3. Balanced `[` ... `]` scan across the response
    for candidate in find_bracket_arrays(trimmed) {
        if let Ok(list) = serde_json::from_str::<Vec<RawProposal>>(candidate) {
            return Ok(list);
        }
    }

    bail!("Failed to extract a valid JSON array of skill proposals from harness output")
}

fn extract_fenced_blocks(text: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("```") {
        let after_ticks = &rest[start + 3..];
        let body_start = match after_ticks.find('\n') {
            Some(nl) => nl + 1,
            None => break,
        };
        let body = &after_ticks[body_start..];
        if let Some(end) = body.find("```") {
            blocks.push(&body[..end]);
            rest = &body[end + 3..];
        } else {
            break;
        }
    }
    blocks
}

fn find_bracket_arrays(text: &str) -> Vec<&str> {
    let mut candidates = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'[' {
            let start = i;
            let mut depth: usize = 0;
            let mut in_string = false;
            let mut escaped = false;
            let mut j = i;

            while j < bytes.len() {
                let b = bytes[j];
                if in_string {
                    if escaped {
                        escaped = false;
                    } else if b == b'\\' {
                        escaped = true;
                    } else if b == b'"' {
                        in_string = false;
                    }
                } else {
                    match b {
                        b'"' => in_string = true,
                        b'[' => depth += 1,
                        b']' => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                candidates.push(&text[start..=j]);
                                i = j;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                j += 1;
            }
        }
        i += 1;
    }

    candidates
}

pub fn sanitize_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in raw.trim().to_ascii_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            last_dash = false;
        } else if (c == '-' || c == '_' || c == ' ') && !out.is_empty() && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;

    struct MockHarness {
        response: String,
    }

    impl Harness for MockHarness {
        fn run(&self, _prompt: &str) -> Result<String> {
            Ok(self.response.clone())
        }
    }

    #[test]
    fn parses_plain_json_array() {
        let mock = MockHarness {
            response: r#"[
                {
                    "slug": "use-pnpm-not-npm",
                    "scope": "global",
                    "title": "Всегда использовать pnpm вместо npm",
                    "trigger": "При установке пакетов",
                    "body": "Используй pnpm",
                    "evidence": "Пользователь остановил npm install"
                }
            ]"#
            .to_string(),
        };
        let raw = mock.run("prompt").unwrap();
        let proposals = parse_proposals(&raw, "my-app").unwrap();
        assert_eq!(proposals.len(), 1);
        assert_eq!(proposals[0].slug, "use-pnpm-not-npm");
        assert_eq!(proposals[0].scope, Scope::Global);
    }

    #[test]
    fn parses_markdown_fenced_json_with_surrounding_text() {
        let mock = MockHarness {
            response: r#"Вот найденные правила:

```json
[
  {
    "slug": "Prisma_Migrations!",
    "scope": "project",
    "title": "Гонять миграции через docker-compose",
    "trigger": "При изменении схемы БД",
    "body": "Запускай миграции внутри docker-compose",
    "evidence": "Пользователь поправил запуск prisma migrate"
  }
]
```

Надеюсь, это поможет!"#
                .to_string(),
        };
        let raw = mock.run("prompt").unwrap();
        let proposals = parse_proposals(&raw, "my-app").unwrap();
        assert_eq!(proposals.len(), 1);
        assert_eq!(proposals[0].slug, "prisma-migrations");
        assert_eq!(proposals[0].scope, Scope::Project("my-app".to_string()));
    }

    #[test]
    fn parses_unwrapped_json_with_prose_around_it() {
        let raw = r#"Анализ завершен. Результат: [{"slug":"no-any","scope":"global","title":"Не использовать any","trigger":"TS код","body":"Пиши строгие типы","evidence":"Правка типов"}] Конец."#;
        let proposals = parse_proposals(raw, "web").unwrap();
        assert_eq!(proposals.len(), 1);
        assert_eq!(proposals[0].slug, "no-any");
    }

    #[test]
    fn parses_empty_array() {
        let raw = "Ничего не найдено:\n```json\n[]\n```";
        let proposals = parse_proposals(raw, "web").unwrap();
        assert!(proposals.is_empty());
    }

    #[test]
    fn builds_prompt_from_custom_template() {
        let digest = Digest {
            session_id: "s1".to_string(),
            source: "codex".to_string(),
            project_name: "demo".to_string(),
            last_activity: 100,
            rendered_markdown: "HELLO_DIGEST".to_string(),
        };
        let custom = "Project={project}; Source={source_session}; Existing:\n{existing_skills}\nCand:\n{existing_candidates}\nBody:{digest}";
        let out = build_prompt(
            &digest,
            &["Rule A".to_string()],
            &[("cand-slug".to_string(), "Cand Title".to_string())],
            custom,
        );
        assert!(out.contains("Project=demo"));
        assert!(out.contains("Source=codex:s1"));
        assert!(out.contains("- Rule A"));
        assert!(out.contains("- `cand-slug`: Cand Title"));
        assert!(out.contains("Body:HELLO_DIGEST"));
    }
}
