//! Skills (`~/.odex/skills/<name>/SKILL.md`, `.odex/skills/`, plugins) and
//! the memories block injected into the system prompt.

use std::path::{Path, PathBuf};

use odex_config::Settings;
use odex_protocol::*;

use crate::engine::Engine;

/// Split `---\nkey: value\n---\nbody` into its front matter (one `key: value` per line) and body.
/// Text without front matter is all body.
pub fn front_matter(text: &str) -> (std::collections::BTreeMap<String, String>, String) {
    let t = text.trim_start_matches('\u{feff}');
    let mut map = std::collections::BTreeMap::new();
    if let Some(rest) = t.strip_prefix("---") {
        if let Some(end) = rest.find("\n---") {
            for line in rest[..end].lines() {
                if let Some((k, v)) = line.split_once(':') {
                    map.insert(k.trim().to_string(), v.trim().trim_matches('"').trim_matches('\'').to_string());
                }
            }
            return (map, rest[end + 4..].trim_start_matches(['\r', '\n']).to_string());
        }
    }
    (map, t.to_string())
}

/// Parse `---\nname: x\ndescription: y\n---\nbody`.
pub fn parse_skill_md(text: &str) -> (Option<String>, Option<String>, String) {
    let (mut fm, body) = front_matter(text);
    (fm.remove("name"), fm.remove("description"), body)
}

fn scan(dir: &Path, scope: SkillScope, plugin: Option<&str>, disabled: &[String], out: &mut Vec<SkillInfo>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let md = p.join("SKILL.md");
        if !md.is_file() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&md) else { continue };
        let (name, desc, _) = parse_skill_md(&text);
        let name = name.unwrap_or_else(|| e.file_name().to_string_lossy().to_string());
        if out.iter().any(|s| s.name == name) {
            continue; // earlier scope wins (project over user)
        }
        out.push(SkillInfo {
            enabled: !disabled.contains(&name),
            name,
            description: desc.unwrap_or_default(),
            path: md.to_string_lossy().to_string(),
            scope,
            plugin: plugin.map(String::from),
        });
    }
}

pub fn user_skills_dir(engine: &Engine) -> PathBuf {
    engine.home.skills_dir()
}

/// Skills visible from a project root: project (trusted only), user, plugins.
pub fn list(engine: &Engine, root: Option<&Path>, s: &Settings) -> Vec<SkillInfo> {
    let mut out = Vec::new();
    if let Some(r) = root {
        if engine.is_trusted(r) {
            scan(&odex_config::project_dir(r).join("skills"), SkillScope::Project, None, &s.disabled_skills, &mut out);
        }
    }
    scan(&engine.home.skills_dir(), SkillScope::User, None, &s.disabled_skills, &mut out);
    for (plugin_id, dir) in crate::plugins::skill_dirs(engine) {
        scan(&dir, SkillScope::Plugin, Some(&plugin_id), &s.disabled_skills, &mut out);
    }
    // built-in skills come last, so a user or project skill of the same name overrides them
    if let Some(dir) = builtin_skills_dir(engine) {
        scan(&dir, SkillScope::Builtin, None, &s.disabled_skills, &mut out);
    }
    out
}

/// Skills compiled into the engine: (folder name, SKILL.md).
pub const BUILTIN_SKILLS: &[(&str, &str)] = &[
    ("skill-creator", include_str!("builtin_skills/skill-creator/SKILL.md")),
    ("plugin-creator", include_str!("builtin_skills/plugin-creator/SKILL.md")),
];

/// Write the built-in skills under `~/.odex/builtin-skills/` (so the agent can
/// `read_file` them like any other skill) and return that folder. Files are
/// rewritten only when their content differs from the compiled-in version.
pub fn builtin_skills_dir(engine: &Engine) -> Option<PathBuf> {
    let root = engine.home.root().join("builtin-skills");
    for (name, text) in BUILTIN_SKILLS {
        let p = root.join(name).join("SKILL.md");
        if std::fs::read_to_string(&p).ok().as_deref() != Some(*text) {
            if let Err(e) = std::fs::create_dir_all(root.join(name)).and_then(|_| std::fs::write(&p, text)) {
                tracing::warn!("could not write built-in skill {name}: {e}");
                return None;
            }
        }
    }
    Some(root)
}

pub fn find(engine: &Engine, root: Option<&Path>, s: &Settings, name: &str) -> Option<(SkillInfo, String)> {
    let name = name.trim_start_matches(['$', '@']);
    let info = list(engine, root, s).into_iter().find(|k| k.name.eq_ignore_ascii_case(name))?;
    let text = std::fs::read_to_string(&info.path).ok()?;
    let (_, _, body) = parse_skill_md(&text);
    Some((info, body))
}

pub fn write_skill(dir: &Path, name: &str, description: &str, body: &str) -> std::io::Result<PathBuf> {
    let safe: String =
        name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let d = dir.join(&safe);
    std::fs::create_dir_all(&d)?;
    let p = d.join("SKILL.md");
    std::fs::write(
        &p,
        format!("---\nname: {name}\ndescription: {}\n---\n\n{}\n", description.replace('\n', " "), body.trim()),
    )?;
    Ok(p)
}

/// Approved memories within the token budget (empty unless enabled for the thread).
pub fn memories_block(engine: &Engine, t: &Thread, s: &Settings) -> String {
    if !(s.memories_enabled && t.memories_enabled) {
        return String::new();
    }
    let store = odex_memories::MemoryStore::new(engine.home.memories_dir());
    let root = engine.thread_root(t);
    let est = odex_llm::tokens::TokenEstimator::default();
    store
        .injection_block(Some(&root), s.memories_max_tokens.min(s.context.memories_max_tokens) as usize, &|x: &str| {
            est.text(x) as usize
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter() {
        let (n, d, b) = parse_skill_md("---\nname: deploy\ndescription: \"Ship it\"\n---\n\nRun the script.\n");
        assert_eq!(n.as_deref(), Some("deploy"));
        assert_eq!(d.as_deref(), Some("Ship it"));
        assert_eq!(b.trim(), "Run the script.");
        let (n, _, b) = parse_skill_md("just text");
        assert!(n.is_none());
        assert_eq!(b, "just text");
    }
}
