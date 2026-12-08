//! Plugins: bundles of skills, slash commands, MCP servers, hooks and project actions.
//!
//! * Installed plugins live in `~/.odex/plugins/<id>/`; `plugins.json` there records where each
//!   came from, whether it is enabled and the content hash the user trusted.
//! * The directory offers plugins to install: the ones that ship with Odex (the repository's
//!   `plugins/` folder, compiled in by `build.rs`) and those of marketplaces the user added (a
//!   git repository or a folder that holds several plugins).
//! * A plugin is described by `odex-plugin.toml`. A Codex (`.codex-plugin/plugin.json`) or
//!   Claude Code (`.claude-plugin/plugin.json`) plugin is read too, for its skills, commands and
//!   MCP servers.
//!
//! Nothing a plugin brings is used until it is trusted at its current content hash. Plugins that
//! ship with Odex are trusted as installed; everything else is reviewed by the user first.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use odex_protocol::config_types::{HooksToml, McpServerToml};
use odex_protocol::*;

use crate::engine::Engine;

pub const MANIFEST: &str = "odex-plugin.toml";
/// Manifests of other agents' plugins that are read too: (path, format).
const FOREIGN_MANIFESTS: [(&str, &str); 2] =
    [(".codex-plugin/plugin.json", "codex"), (".claude-plugin/plugin.json", "claude")];
/// Marketplace id of the plugins compiled into the engine.
pub const BUILTIN: &str = "builtin";
const CATALOG_DIR: &str = ".catalog";
const MAX_COMMAND_BYTES: u64 = 32 * 1024;
/// Placeholders for the plugin's own folder in MCP commands, arguments and environment values.
const ROOT_VARS: [&str; 4] = ["${ODEX_PLUGIN_ROOT}", "${PLUGIN_ROOT}", "${CLAUDE_PLUGIN_ROOT}", "${CODEX_PLUGIN_ROOT}"];

// BUNDLED: (plugin id, [(relative path, bytes)])
include!(concat!(env!("OUT_DIR"), "/bundled_plugins.rs"));

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Entry {
    source: String,
    enabled: bool,
    trusted_hash: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Market {
    source: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Registry {
    #[serde(default)]
    plugins: BTreeMap<String, Entry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    marketplaces: BTreeMap<String, Market>,
}

/// An MCP server in a plugin manifest: the usual settings, plus the systems it runs on and
/// per-system command lines.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct PluginMcpToml {
    #[serde(flatten)]
    cfg: McpServerToml,
    /// `windows`, `macos`, `linux`; empty means every system.
    platforms: Vec<String>,
    windows: Option<McpServerToml>,
    macos: Option<McpServerToml>,
    linux: Option<McpServerToml>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ManifestToml {
    name: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    homepage: Option<String>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    prompts: Vec<String>,
    #[serde(default)]
    skills: Vec<String>,
    #[serde(default)]
    mcp_servers: BTreeMap<String, PluginMcpToml>,
    #[serde(default)]
    hooks: Option<HooksToml>,
    #[serde(default)]
    actions: Vec<ProjectAction>,
}

fn dir(engine: &Engine) -> PathBuf {
    engine.home.plugins_dir()
}

fn load_registry(engine: &Engine) -> Registry {
    std::fs::read_to_string(dir(engine).join("plugins.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_registry(engine: &Engine, r: &Registry) -> std::io::Result<()> {
    std::fs::create_dir_all(dir(engine))?;
    std::fs::write(dir(engine).join("plugins.json"), serde_json::to_string_pretty(r)?)
}

/// Folder name and registry key of a plugin, from its manifest name.
pub fn plugin_id(name: &str) -> String {
    let id: String = name
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' })
        .collect();
    id.trim_matches('-').to_string()
}

/// `rel` under `root`, or `None` when it is absolute or climbs out with `..`.
fn inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim();
    let p = Path::new(rel);
    if p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return None;
    }
    Some(p.components().filter(|c| matches!(c, Component::Normal(_))).fold(root.to_path_buf(), |acc, c| acc.join(c)))
}

pub fn has_manifest(dir: &Path) -> bool {
    dir.join(MANIFEST).is_file() || FOREIGN_MANIFESTS.iter().any(|(p, _)| dir.join(p).is_file())
}

/// The server as it runs on `os`, or `None` when the plugin does not offer it there.
fn mcp_for_os(m: PluginMcpToml, os: &str) -> Option<McpServerToml> {
    if !m.platforms.is_empty() && !m.platforms.iter().any(|p| p.eq_ignore_ascii_case(os)) {
        return None;
    }
    let mut cfg = m.cfg;
    let over = match os {
        "windows" => m.windows,
        "macos" => m.macos,
        "linux" => m.linux,
        _ => None,
    };
    if let Some(o) = over {
        // a command line is one thing: its arguments come with it
        if o.command.is_some() {
            cfg.command = o.command;
            cfg.args = o.args;
        } else if !o.args.is_empty() {
            cfg.args = o.args;
        }
        if o.url.is_some() {
            cfg.url = o.url;
        }
        if o.cwd.is_some() {
            cfg.cwd = o.cwd;
        }
        cfg.env.extend(o.env);
    }
    (cfg.command.is_some() || cfg.url.is_some()).then_some(cfg)
}

fn read_toml_manifest(p: &Path) -> anyhow::Result<PluginManifest> {
    let text = std::fs::read_to_string(p.join(MANIFEST))?;
    let m: ManifestToml = toml::from_str(&text)?;
    let os = std::env::consts::OS;
    Ok(PluginManifest {
        name: m.name,
        version: m.version,
        description: m.description,
        author: m.author,
        skills: m.skills,
        mcp_servers: m.mcp_servers.into_iter().filter_map(|(k, v)| mcp_for_os(v, os).map(|c| (k, c))).collect(),
        hooks: m.hooks,
        actions: m.actions,
        display_name: m.display_name,
        category: m.category,
        keywords: m.keywords,
        homepage: m.homepage,
        license: m.license,
        prompts: m.prompts,
        commands: vec![],
        format: "odex".into(),
    })
}

fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        _ => vec![],
    }
}

fn string_map(v: Option<&Value>) -> BTreeMap<String, String> {
    v.and_then(Value::as_object)
        .map(|o| o.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
        .unwrap_or_default()
}

/// MCP servers in the `.mcp.json` shape: `{"mcpServers": {name: {command, args, env, url, ...}}}`
/// or the name map itself.
fn mcp_from_json(v: &Value) -> BTreeMap<String, McpServerToml> {
    let map = v.get("mcpServers").or_else(|| v.get("mcp_servers")).unwrap_or(v);
    let mut out = BTreeMap::new();
    for (name, s) in map.as_object().into_iter().flatten() {
        let str_of = |k: &str| s.get(k).and_then(Value::as_str).map(String::from);
        let cfg = McpServerToml {
            command: str_of("command"),
            args: strings(s.get("args")),
            env: string_map(s.get("env")),
            cwd: str_of("cwd"),
            url: str_of("url"),
            headers: string_map(s.get("headers").or_else(|| s.get("http_headers"))),
            bearer_token_env_var: str_of("bearer_token_env_var"),
            ..Default::default()
        };
        if cfg.command.is_some() || cfg.url.is_some() {
            out.insert(name.clone(), cfg);
        }
    }
    out
}

/// A Codex or Claude Code plugin: name and description from `plugin.json`, skills from the
/// folders it names (default `skills/`), MCP servers from `.mcp.json` or the manifest. Its hooks
/// and app connectors are not carried over: they are written for another agent's events.
fn read_json_manifest(p: &Path, rel: &str, format: &str) -> anyhow::Result<PluginManifest> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(p.join(rel))?)?;
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(String::from);
    let iface = v.get("interface").cloned().unwrap_or(Value::Null);
    let author = match v.get("author") {
        Some(Value::String(a)) => Some(a.clone()),
        Some(o) => text(o, "name"),
        None => text(&iface, "developerName"),
    };
    let skills: Vec<String> = strings(v.get("skills")).into_iter().filter(|d| inside(p, d).is_some()).collect();
    let mcp_servers = match v.get("mcpServers") {
        Some(Value::String(file)) => inside(p, file)
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map(|j| mcp_from_json(&j))
            .unwrap_or_default(),
        Some(inline @ Value::Object(_)) => mcp_from_json(inline),
        _ => std::fs::read_to_string(p.join(".mcp.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map(|j| mcp_from_json(&j))
            .unwrap_or_default(),
    };
    Ok(PluginManifest {
        name: text(&v, "name").unwrap_or_default(),
        version: text(&v, "version"),
        description: text(&v, "description").or_else(|| text(&iface, "shortDescription")),
        author,
        skills,
        mcp_servers,
        hooks: None,
        actions: vec![],
        display_name: text(&iface, "displayName"),
        category: text(&iface, "category"),
        keywords: strings(v.get("keywords")),
        homepage: text(&v, "homepage").or_else(|| text(&iface, "websiteURL")),
        license: text(&v, "license"),
        prompts: strings(iface.get("defaultPrompt")),
        commands: vec![],
        format: format.into(),
    })
}

/// Slash commands: every `commands/<name>.md`, with optional `description` and `argument-hint`
/// front matter. The body is the prompt.
fn read_commands(root: &Path) -> Vec<PluginCommand> {
    let Ok(rd) = std::fs::read_dir(root.join("commands")) else { return vec![] };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("md")))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for f in files {
        if std::fs::metadata(&f).map(|m| m.len() > MAX_COMMAND_BYTES).unwrap_or(true) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        let name: String = f
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' })
            .collect();
        let (fm, body) = crate::skills::front_matter(&text);
        if name.is_empty() || body.trim().is_empty() {
            continue;
        }
        out.push(PluginCommand {
            name,
            description: fm.get("description").cloned().unwrap_or_default(),
            argument_hint: fm
                .get("argument-hint")
                .or_else(|| fm.get("argument_hint"))
                .cloned()
                .filter(|s| !s.is_empty()),
            prompt: body.trim().to_string(),
        });
    }
    out
}

fn read_manifest(p: &Path) -> anyhow::Result<PluginManifest> {
    let mut m = if p.join(MANIFEST).is_file() {
        read_toml_manifest(p)?
    } else if let Some((rel, format)) = FOREIGN_MANIFESTS.iter().find(|(rel, _)| p.join(rel).is_file()) {
        read_json_manifest(p, rel, format)?
    } else {
        anyhow::bail!("{} has no {MANIFEST}", p.display());
    };
    if plugin_id(&m.name).is_empty() {
        anyhow::bail!("plugin manifest has no name");
    }
    m.commands = read_commands(p);
    Ok(m)
}

fn skill_folders(root: &Path, m: &PluginManifest) -> Vec<PathBuf> {
    if m.skills.is_empty() {
        vec![root.join("skills")]
    } else {
        m.skills.iter().filter_map(|d| inside(root, d)).collect()
    }
}

fn skill_names(root: &Path, m: &PluginManifest) -> Vec<String> {
    let mut out = Vec::new();
    for d in skill_folders(root, m) {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(text) = std::fs::read_to_string(e.path().join("SKILL.md")) else { continue };
            let (name, _, _) = crate::skills::parse_skill_md(&text);
            out.push(name.unwrap_or_else(|| e.file_name().to_string_lossy().to_string()));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Content hash over every file (sorted relative paths + bytes).
pub fn content_hash(root: &Path) -> String {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.file_name().map(|n| n == ".git").unwrap_or(false) {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else {
                files.push(p);
            }
        }
    }
    files.sort();
    let mut h = Sha256::new();
    for f in files {
        h.update(f.strip_prefix(root).unwrap_or(&f).to_string_lossy().replace('\\', "/").as_bytes());
        h.update([0]);
        if let Ok(b) = std::fs::read(&f) {
            h.update(&b);
        }
        h.update([0]);
    }
    hex::encode(&h.finalize()[..16])
}

fn info(engine: &Engine, id: &str, e: &Entry) -> Option<PluginInfo> {
    let path = dir(engine).join(id);
    let manifest = read_manifest(&path).ok()?;
    let hash = content_hash(&path);
    Some(PluginInfo {
        id: id.to_string(),
        skill_names: skill_names(&path, &manifest),
        builtin: e.source.starts_with("builtin:"),
        manifest,
        path: path.to_string_lossy().to_string(),
        source: e.source.clone(),
        enabled: e.enabled,
        trusted: e.trusted_hash.as_deref() == Some(hash.as_str()),
        hash,
    })
}

pub fn list(engine: &Engine) -> Vec<PluginInfo> {
    let r = load_registry(engine);
    r.plugins.iter().filter_map(|(id, e)| info(engine, id, e)).collect()
}

fn active(engine: &Engine) -> Vec<PluginInfo> {
    list(engine).into_iter().filter(|p| p.enabled && p.trusted).collect()
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let p = e.path();
        if p.file_name().map(|n| n == ".git" || n == "node_modules").unwrap_or(false) {
            continue;
        }
        let dest = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &dest)?;
        } else {
            std::fs::copy(&p, &dest)?;
        }
    }
    Ok(())
}

fn is_git(source: &str) -> bool {
    source.starts_with("http://")
        || source.starts_with("https://")
        || source.starts_with("git@")
        || source.starts_with("ssh://")
        || source.ends_with(".git")
}

async fn git_clone(source: &str, dest: &Path) -> anyhow::Result<()> {
    if dest.exists() {
        std::fs::remove_dir_all(dest)?;
    }
    // `--` keeps a source that starts with a dash from being read as an option
    let out =
        tokio::process::Command::new("git").args(["clone", "--depth", "1", "--", source]).arg(dest).output().await?;
    if !out.status.success() {
        anyhow::bail!("git clone failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Stop the MCP servers of an installed plugin, so that its folder can be replaced or removed:
/// a running server works in that folder, which keeps it busy on Windows.
async fn release(engine: &Engine, id: &str) {
    let names = server_names(engine, id);
    if names.is_empty() {
        return;
    }
    let mut servers = crate::extensions::mcp_config(engine);
    servers.retain(|name, _| !names.contains(name));
    engine.ext.mcp.set_servers(servers).await;
}

/// Remove a folder, waiting a moment for a process that was just stopped to let go of it.
async fn remove_dir(path: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) if tries >= 30 => return Err(e),
            Err(_) => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    }
}

fn staging_dir(engine: &Engine) -> PathBuf {
    engine.home.tmp_dir().join(format!("plugin-{}", uuid::Uuid::new_v4().simple()))
}

/// Move a staged plugin folder into place and record it. `trusted` is for plugins compiled
/// into the engine; anything else stays disabled until the user reviews it, unless its files are
/// exactly the ones they trusted before.
async fn finish_install(engine: &Engine, staging: PathBuf, source: &str, trusted: bool) -> anyhow::Result<PluginInfo> {
    let manifest = match read_manifest(&staging) {
        Ok(m) => m,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
    };
    let id = plugin_id(&manifest.name);
    let dest = dir(engine).join(&id);
    if dest.exists() {
        release(engine, &id).await;
        remove_dir(&dest).await?;
    }
    std::fs::create_dir_all(dir(engine))?;
    if std::fs::rename(&staging, &dest).is_err() {
        copy_dir(&staging, &dest)?;
        let _ = std::fs::remove_dir_all(&staging);
    }
    let hash = content_hash(&dest);
    let mut r = load_registry(engine);
    let entry = match r.plugins.get(&id) {
        _ if trusted => Entry { source: source.to_string(), enabled: true, trusted_hash: Some(hash) },
        Some(before) if before.trusted_hash.as_deref() == Some(hash.as_str()) => {
            Entry { source: source.to_string(), ..before.clone() }
        }
        _ => Entry { source: source.to_string(), enabled: false, trusted_hash: None },
    };
    r.plugins.insert(id.clone(), entry);
    save_registry(engine, &r)?;
    info(engine, &id, &r.plugins[&id]).ok_or_else(|| anyhow::anyhow!("installed plugin is unreadable"))
}

/// Install (copy or clone) a plugin. It starts untrusted and disabled until
/// the user reviews it (`plugins/trust`).
pub async fn install(engine: &Engine, source: &str) -> anyhow::Result<PluginInfo> {
    let source = source.trim();
    let staging = staging_dir(engine);
    if is_git(source) {
        git_clone(source, &staging).await?;
    } else {
        let src = PathBuf::from(source);
        if !has_manifest(&src) {
            anyhow::bail!("{source} has no {MANIFEST} (or a Codex or Claude Code plugin manifest)");
        }
        copy_dir(&src, &staging)?;
    }
    finish_install(engine, staging, source, false).await
}

/// Trust (and enable) a plugin at a reviewed hash.
pub fn trust(engine: &Engine, id: &str, hash: &str, trusted: bool) -> anyhow::Result<PluginInfo> {
    let mut r = load_registry(engine);
    let e = r.plugins.get_mut(id).ok_or_else(|| anyhow::anyhow!("plugin {id} not installed"))?;
    let current = content_hash(&dir(engine).join(id));
    if trusted {
        if current != hash {
            anyhow::bail!("plugin files changed since review; review again");
        }
        e.trusted_hash = Some(current);
        e.enabled = true;
    } else {
        e.trusted_hash = None;
        e.enabled = false;
    }
    let e = e.clone();
    save_registry(engine, &r)?;
    info(engine, id, &e).ok_or_else(|| anyhow::anyhow!("plugin unreadable"))
}

pub fn set_enabled(engine: &Engine, id: &str, enabled: bool) -> anyhow::Result<()> {
    let mut r = load_registry(engine);
    let e = r.plugins.get_mut(id).ok_or_else(|| anyhow::anyhow!("plugin {id} not installed"))?;
    e.enabled = enabled;
    save_registry(engine, &r)?;
    Ok(())
}

pub async fn remove(engine: &Engine, id: &str) -> anyhow::Result<()> {
    let mut r = load_registry(engine);
    if !r.plugins.contains_key(id) {
        anyhow::bail!("plugin {id} not installed");
    }
    release(engine, id).await;
    r.plugins.remove(id);
    save_registry(engine, &r)?;
    remove_dir(&dir(engine).join(id)).await?;
    Ok(())
}

// ------------------------------------------------------------------ directory

fn child_dirs(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(root)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn write_bundled(files: &[(&str, &[u8])], dest: &Path) -> std::io::Result<()> {
    for (rel, bytes) in files {
        let p = dest.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&p, bytes)?;
    }
    Ok(())
}

/// The plugins compiled into the engine, written under `plugins/.catalog/builtin/` so the
/// directory reads them like any other folder. Rewritten when the engine's set changes.
fn builtin_root(engine: &Engine) -> PathBuf {
    static STAMP: Lazy<String> = Lazy::new(|| {
        let mut h = Sha256::new();
        for (id, files) in BUNDLED {
            h.update(id.as_bytes());
            for (rel, bytes) in *files {
                h.update(rel.as_bytes());
                h.update([0]);
                h.update(bytes);
                h.update([0]);
            }
        }
        hex::encode(&h.finalize()[..16])
    });
    let catalog = dir(engine).join(CATALOG_DIR);
    let root = catalog.join(BUILTIN);
    let stamp_file = catalog.join("builtin.stamp");
    if root.is_dir() && std::fs::read_to_string(&stamp_file).ok().as_deref() == Some(STAMP.as_str()) {
        return root;
    }
    let _ = std::fs::remove_dir_all(&root);
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(&root)?;
        for (id, files) in BUNDLED {
            write_bundled(files, &root.join(id))?;
        }
        std::fs::write(&stamp_file, STAMP.as_bytes())
    };
    if let Err(e) = write() {
        tracing::warn!("could not write the built-in plugins: {e}");
    }
    root
}

fn market_root(engine: &Engine, id: &str, m: &Market) -> PathBuf {
    if is_git(&m.source) {
        dir(engine).join(CATALOG_DIR).join(id)
    } else {
        PathBuf::from(&m.source)
    }
}

/// The plugin folders of a marketplace and its name: the folders its index file lists
/// (`marketplace.json`, also where Codex and Claude Code keep theirs), else the folder itself and
/// every direct child (and child of `plugins/`) that has a plugin manifest.
fn discover(root: &Path) -> (Option<String>, Vec<PathBuf>) {
    const INDEXES: [&str; 4] = [
        "marketplace.json",
        ".agents/plugins/marketplace.json",
        ".codex-plugin/marketplace.json",
        ".claude-plugin/marketplace.json",
    ];
    for idx in INDEXES {
        let Some(v) = std::fs::read_to_string(root.join(idx)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())
        else {
            continue;
        };
        let name = v
            .get("interface")
            .and_then(|i| i.get("displayName"))
            .or_else(|| v.get("name"))
            .and_then(Value::as_str)
            .map(String::from);
        let base = v.get("metadata").and_then(|m| m.get("pluginRoot")).and_then(Value::as_str).unwrap_or("");
        let mut dirs: Vec<PathBuf> = Vec::new();
        for p in v.get("plugins").and_then(Value::as_array).into_iter().flatten() {
            let rel = match p.get("source") {
                Some(Value::String(s)) => Some(s.as_str()),
                Some(o) => o.get("path").and_then(Value::as_str),
                None => None,
            };
            let Some(rel) = rel else { continue };
            let found = inside(root, rel)
                .filter(|d| has_manifest(d))
                .or_else(|| inside(root, base).and_then(|b| inside(&b, rel)).filter(|d| has_manifest(d)));
            if let Some(d) = found {
                if !dirs.contains(&d) {
                    dirs.push(d);
                }
            }
        }
        if !dirs.is_empty() {
            return (name, dirs);
        }
    }
    let mut dirs = Vec::new();
    if has_manifest(root) {
        dirs.push(root.to_path_buf());
    }
    for d in child_dirs(root).into_iter().chain(child_dirs(&root.join("plugins"))) {
        if has_manifest(&d) && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    (None, dirs)
}

fn catalog_source(market: &str, id: &str) -> String {
    if market == BUILTIN {
        format!("builtin:{id}")
    } else {
        format!("marketplace:{market}/{id}")
    }
}

fn catalog_entries(market: &str, dirs: &[PathBuf], installed: &[PluginInfo]) -> Vec<PluginCatalogEntry> {
    let mut out: Vec<PluginCatalogEntry> = Vec::new();
    for d in dirs {
        let Ok(manifest) = read_manifest(d) else { continue };
        let id = plugin_id(&manifest.name);
        if out.iter().any(|e| e.id == id) {
            continue;
        }
        let hash = content_hash(d);
        let inst = installed.iter().find(|p| p.id == id);
        out.push(PluginCatalogEntry {
            marketplace: market.to_string(),
            skill_names: skill_names(d, &manifest),
            installed: inst.is_some(),
            update_available: inst.is_some_and(|p| p.source == catalog_source(market, &id) && p.hash != hash),
            hash,
            manifest,
            id,
        });
    }
    out
}

/// Everything the directory offers, with what is installed already.
pub fn catalog(engine: &Engine) -> PluginCatalogResponse {
    let r = load_registry(engine);
    let installed = list(engine);
    let builtin = catalog_entries(BUILTIN, &child_dirs(&builtin_root(engine)), &installed);
    let mut marketplaces = vec![PluginMarketplace {
        id: BUILTIN.into(),
        name: "Odex".into(),
        source: "Shipped with Odex".into(),
        builtin: true,
        plugins: builtin.len() as u32,
        error: None,
    }];
    let mut plugins = builtin;
    for (id, m) in &r.marketplaces {
        let root = market_root(engine, id, m);
        let (name, entries, error) = if root.is_dir() {
            let (name, dirs) = discover(&root);
            (name, catalog_entries(id, &dirs, &installed), None)
        } else {
            (None, vec![], Some(format!("{} is missing; refresh the marketplace", root.display())))
        };
        marketplaces.push(PluginMarketplace {
            id: id.clone(),
            name: name.or_else(|| m.name.clone()).unwrap_or_else(|| id.clone()),
            source: m.source.clone(),
            builtin: false,
            plugins: entries.len() as u32,
            error,
        });
        plugins.extend(entries);
    }
    PluginCatalogResponse { marketplaces, plugins }
}

/// Install a plugin the directory offers. A built-in plugin is written from the bytes compiled
/// into the engine and trusted; a marketplace plugin is copied and waits for review.
pub async fn install_from_catalog(engine: &Engine, market: &str, id: &str) -> anyhow::Result<PluginInfo> {
    let staging = staging_dir(engine);
    if market == BUILTIN {
        let (_, files) = BUNDLED
            .iter()
            .find(|(bid, _)| *bid == id)
            .ok_or_else(|| anyhow::anyhow!("Odex ships no plugin named {id}"))?;
        write_bundled(files, &staging)?;
        return finish_install(engine, staging, &catalog_source(market, id), true).await;
    }
    let r = load_registry(engine);
    let m = r.marketplaces.get(market).ok_or_else(|| anyhow::anyhow!("marketplace {market} is not added"))?;
    let root = market_root(engine, market, m);
    let src = discover(&root)
        .1
        .into_iter()
        .find(|d| read_manifest(d).map(|m| plugin_id(&m.name) == id).unwrap_or(false))
        .ok_or_else(|| anyhow::anyhow!("marketplace {market} has no plugin {id}"))?;
    copy_dir(&src, &staging)?;
    finish_install(engine, staging, &catalog_source(market, id), false).await
}

/// Add a marketplace: a git repository (cloned under `plugins/.catalog/`) or a folder (read in place).
pub async fn marketplace_add(engine: &Engine, source: &str) -> anyhow::Result<()> {
    let source = source.trim();
    if source.is_empty() {
        anyhow::bail!("give a git URL or a folder");
    }
    let mut r = load_registry(engine);
    if r.marketplaces.values().any(|m| m.source == source) {
        anyhow::bail!("that marketplace is already added");
    }
    let last = source.trim_end_matches(['/', '\\']).rsplit(['/', '\\', ':']).next().unwrap_or("");
    let base = plugin_id(last.trim_end_matches(".git"));
    let base = if base.is_empty() || base == BUILTIN { "marketplace".to_string() } else { base };
    let mut id = base.clone();
    let mut n = 2;
    while r.marketplaces.contains_key(&id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    let market = Market { source: source.to_string(), name: None };
    let root = market_root(engine, &id, &market);
    if is_git(source) {
        git_clone(source, &root).await?;
    } else if !root.is_dir() {
        anyhow::bail!("{source} is not a folder");
    }
    let (name, dirs) = discover(&root);
    if dirs.is_empty() {
        if is_git(source) {
            let _ = std::fs::remove_dir_all(&root);
        }
        anyhow::bail!(
            "no plugins found there: a plugin is a folder with {MANIFEST} (or a Codex or Claude Code manifest)"
        );
    }
    r.marketplaces.insert(id, Market { name, ..market });
    save_registry(engine, &r)?;
    Ok(())
}

/// Fetch a git marketplace again (a folder is read in place, so there is nothing to do).
pub async fn marketplace_refresh(engine: &Engine, id: &str) -> anyhow::Result<()> {
    if id == BUILTIN {
        return Ok(());
    }
    let r = load_registry(engine);
    let m = r.marketplaces.get(id).ok_or_else(|| anyhow::anyhow!("marketplace {id} is not added"))?;
    if !is_git(&m.source) {
        return Ok(());
    }
    let root = market_root(engine, id, m);
    let pulled = root.join(".git").is_dir()
        && tokio::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["pull", "--ff-only", "--depth", "1"])
            .output()
            .await
            .map(|o| o.status.success())
            .unwrap_or(false);
    if !pulled {
        git_clone(&m.source, &root).await?;
    }
    Ok(())
}

/// Forget a marketplace. Plugins installed from it stay installed.
pub fn marketplace_remove(engine: &Engine, id: &str) -> anyhow::Result<()> {
    let mut r = load_registry(engine);
    let m = r.marketplaces.remove(id).ok_or_else(|| anyhow::anyhow!("marketplace {id} is not added"))?;
    save_registry(engine, &r)?;
    if is_git(&m.source) {
        let _ = std::fs::remove_dir_all(dir(engine).join(CATALOG_DIR).join(id));
    }
    Ok(())
}

// ------------------------------------------------------------------ what active plugins add

pub fn skill_dirs(engine: &Engine) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for p in active(engine) {
        for d in skill_folders(Path::new(&p.path), &p.manifest) {
            out.push((p.id.clone(), d));
        }
    }
    out
}

/// Name of a plugin's MCP server among all servers: the plugin id, a dash, the server's name
/// (a server named like its plugin keeps the one name).
pub fn server_name(plugin: &str, name: &str) -> String {
    if name == plugin {
        name.to_string()
    } else {
        format!("{plugin}-{name}")
    }
}

fn expand_root(s: &str, root: &str) -> String {
    ROOT_VARS.iter().fold(s.to_string(), |acc, var| acc.replace(var, root))
}

fn plugin_servers(p: &PluginInfo) -> Vec<(String, McpServerToml)> {
    let mut out = Vec::new();
    for (name, mut cfg) in p.manifest.mcp_servers.clone() {
        cfg.command = cfg.command.map(|c| expand_root(&c, &p.path));
        cfg.args = cfg.args.iter().map(|a| expand_root(a, &p.path)).collect();
        for v in cfg.env.values_mut() {
            *v = expand_root(v, &p.path);
        }
        cfg.cwd = Some(cfg.cwd.map(|c| expand_root(&c, &p.path)).unwrap_or_else(|| p.path.clone()));
        out.push((server_name(&p.id, &name), cfg));
    }
    out
}

pub fn mcp_servers(engine: &Engine) -> Vec<(String, McpServerToml)> {
    active(engine).iter().flat_map(plugin_servers).collect()
}

/// Names of the MCP servers one active plugin adds.
pub fn server_names(engine: &Engine, plugin: &str) -> Vec<String> {
    active(engine)
        .iter()
        .filter(|p| p.id == plugin)
        .flat_map(|p| p.manifest.mcp_servers.keys().map(|n| server_name(&p.id, n)).collect::<Vec<_>>())
        .collect()
}

pub fn hooks(engine: &Engine) -> Vec<(String, PathBuf, HooksToml)> {
    active(engine)
        .into_iter()
        .filter_map(|p| p.manifest.hooks.clone().map(|h| (p.id.clone(), PathBuf::from(&p.path), h)))
        .collect()
}

pub fn actions(engine: &Engine) -> Vec<ProjectAction> {
    active(engine).into_iter().flat_map(|p| p.manifest.actions.clone()).collect()
}

/// Slash commands of the active plugins: (plugin id, command). On a name clash the first
/// plugin (by id) keeps the name.
pub fn commands(engine: &Engine) -> Vec<(String, PluginCommand)> {
    let mut out: Vec<(String, PluginCommand)> = Vec::new();
    for p in active(engine) {
        for c in p.manifest.commands {
            if !out.iter().any(|(_, o)| o.name == c.name) {
                out.push((p.id.clone(), c));
            }
        }
    }
    out
}

/// The plugin command a message invokes (`/name arguments`), with its plugin and the arguments.
pub fn command_for_text(engine: &Engine, text: &str) -> Option<(String, PluginCommand, String)> {
    let rest = text.trim_start().strip_prefix('/')?;
    let (name, args) = match rest.find(char::is_whitespace) {
        Some(i) => (&rest[..i], rest[i..].trim()),
        None => (rest, ""),
    };
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    commands(engine).into_iter().find(|(_, c)| c.name.eq_ignore_ascii_case(name)).map(|(p, c)| (p, c, args.to_string()))
}

/// A command's prompt with the arguments in place of `$ARGUMENTS` (appended when it has none).
pub fn expand_command(c: &PluginCommand, args: &str) -> String {
    if c.prompt.contains("$ARGUMENTS") {
        c.prompt.replace("$ARGUMENTS", args)
    } else if args.is_empty() {
        c.prompt.clone()
    } else {
        format!("{}\n\n{args}", c.prompt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_with_per_system_servers() {
        let m: ManifestToml = toml::from_str(
            r#"
name = "roblox-studio"
display_name = "Roblox Studio"
prompts = ["Play-test the place"]

[mcp_servers.roblox-studio]
purpose = "Roblox game development"
keywords = ["roblox", "luau"]
activation = "on_demand"
startup_timeout_ms = 30000
platforms = ["windows", "macos"]

[mcp_servers.roblox-studio.windows]
command = "cmd.exe"
args = ["/c", "mcp.bat"]

[mcp_servers.roblox-studio.macos]
command = "/Applications/RobloxStudio.app/Contents/MacOS/StudioMCP"

[mcp_servers.everywhere]
command = "uvx"
args = ["some-server"]
"#,
        )
        .unwrap();
        let studio = m.mcp_servers["roblox-studio"].clone();
        let win = mcp_for_os(studio.clone(), "windows").unwrap();
        assert_eq!(win.command.as_deref(), Some("cmd.exe"));
        assert_eq!(win.args, vec!["/c", "mcp.bat"]);
        assert_eq!(win.purpose.as_deref(), Some("Roblox game development"));
        assert_eq!(win.keywords, vec!["roblox", "luau"]);
        assert_eq!(win.activation.as_deref(), Some("on_demand"));
        assert_eq!(win.startup_timeout_ms, Some(30000));
        let mac = mcp_for_os(studio.clone(), "macos").unwrap();
        assert!(mac.command.unwrap().ends_with("StudioMCP"));
        assert!(mac.args.is_empty());
        assert!(mcp_for_os(studio, "linux").is_none(), "not offered on linux");
        assert!(mcp_for_os(m.mcp_servers["everywhere"].clone(), "linux").is_some());
    }

    #[test]
    fn paths_stay_inside_the_plugin() {
        let root = Path::new("/p");
        assert_eq!(inside(root, "./skills/"), Some(root.join("skills")));
        assert_eq!(inside(root, "a/b"), Some(root.join("a").join("b")));
        assert_eq!(inside(root, ""), Some(root.to_path_buf()));
        assert!(inside(root, "../x").is_none());
        assert!(inside(root, "a/../../x").is_none());
        assert!(inside(root, if cfg!(windows) { "C:\\x" } else { "/x" }).is_none());
    }

    #[test]
    fn codex_and_claude_plugins_are_read() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        std::fs::create_dir_all(p.join(".codex-plugin")).unwrap();
        std::fs::create_dir_all(p.join("skills/deploy")).unwrap();
        std::fs::create_dir_all(p.join("commands")).unwrap();
        std::fs::write(
            p.join(".codex-plugin/plugin.json"),
            r#"{"name": "Ship It", "version": "0.3.0", "description": "Deploys", "author": {"name": "Ada"},
                "skills": "./skills/", "mcpServers": "./.mcp.json",
                "interface": {"displayName": "Ship it", "category": "Coding", "defaultPrompt": ["Deploy to staging"]}}"#,
        )
        .unwrap();
        std::fs::write(
            p.join(".mcp.json"),
            r#"{"mcpServers": {"deployer": {"command": "node", "args": ["${CLAUDE_PLUGIN_ROOT}/server.js"], "env": {"MODE": "x"}}}}"#,
        )
        .unwrap();
        std::fs::write(p.join("skills/deploy/SKILL.md"), "---\nname: deploy\ndescription: Ship\n---\nRun it.\n")
            .unwrap();
        std::fs::write(
            p.join("commands/Ship Now.md"),
            "---\ndescription: Deploy the branch\nargument-hint: [env]\n---\nDeploy to $ARGUMENTS and report.\n",
        )
        .unwrap();
        let m = read_manifest(p).unwrap();
        assert_eq!(m.format, "codex");
        assert_eq!(plugin_id(&m.name), "ship-it");
        assert_eq!(m.author.as_deref(), Some("Ada"));
        assert_eq!(m.display_name.as_deref(), Some("Ship it"));
        assert_eq!(m.prompts, vec!["Deploy to staging"]);
        assert_eq!(m.mcp_servers["deployer"].command.as_deref(), Some("node"));
        assert_eq!(skill_names(p, &m), vec!["deploy"]);
        assert_eq!(m.commands.len(), 1);
        let c = &m.commands[0];
        assert_eq!((c.name.as_str(), c.argument_hint.as_deref()), ("ship-now", Some("[env]")));
        assert_eq!(expand_command(c, "staging"), "Deploy to staging and report.");
        // a folder with no manifest at all is not a plugin
        assert!(read_manifest(&p.join("skills")).is_err());
    }

    #[test]
    fn marketplace_index_and_folder_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for id in ["alpha", "beta"] {
            std::fs::create_dir_all(root.join("plugins").join(id)).unwrap();
            std::fs::write(root.join("plugins").join(id).join(MANIFEST), format!("name = \"{id}\"\n")).unwrap();
        }
        // no index: every folder with a manifest
        let (name, dirs) = discover(root);
        assert!(name.is_none());
        assert_eq!(dirs.len(), 2);
        // an index lists what is offered; entries that leave the folder or point elsewhere are skipped
        std::fs::write(
            root.join("marketplace.json"),
            r#"{"name": "Team plugins", "plugins": [
                {"name": "alpha", "source": "./plugins/alpha"},
                {"name": "evil", "source": "../outside"},
                {"name": "remote", "source": {"source": "github", "repo": "a/b"}}]}"#,
        )
        .unwrap();
        let (name, dirs) = discover(root);
        assert_eq!(name.as_deref(), Some("Team plugins"));
        assert_eq!(dirs, vec![root.join("plugins").join("alpha")]);
    }

    #[test]
    fn bundled_plugins_are_valid() {
        let tmp = tempfile::tempdir().unwrap();
        let mut commands: Vec<String> = Vec::new();
        assert!(!BUNDLED.is_empty(), "the repository's plugins/ folder is compiled in");
        for (id, files) in BUNDLED {
            let dir = tmp.path().join(id);
            write_bundled(files, &dir).unwrap();
            // every system's servers must parse, not only this one's
            let raw: ManifestToml = toml::from_str(&std::fs::read_to_string(dir.join(MANIFEST)).unwrap())
                .unwrap_or_else(|e| panic!("{id}: {e}"));
            for (name, s) in raw.mcp_servers {
                assert!(s.cfg.purpose.is_some(), "{id}: server {name} says what it is for");
            }
            let m = read_manifest(&dir).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(plugin_id(&m.name), *id, "the folder is named after the plugin");
            assert!(m.description.as_deref().is_some_and(|d| !d.is_empty()), "{id} has a description");
            assert!(m.category.is_some(), "{id} has a category");
            let skills = skill_names(&dir, &m);
            assert!(!skills.is_empty(), "{id} has skills");
            for s in &skills {
                let text = std::fs::read_to_string(dir.join("skills").join(s).join("SKILL.md"))
                    .unwrap_or_else(|_| panic!("{id}: skill folder {s} is named after its skill"));
                let (name, desc, body) = crate::skills::parse_skill_md(&text);
                assert_eq!(name.as_deref(), Some(s.as_str()));
                assert!(desc.is_some_and(|d| d.len() > 20), "{id}/{s} has a description");
                assert!(body.len() > 200, "{id}/{s} has a body");
            }
            for c in &m.commands {
                assert!(!c.description.is_empty(), "{id}: /{} has a description", c.name);
                assert!(!commands.contains(&c.name), "/{} is defined twice", c.name);
                commands.push(c.name.clone());
            }
        }
    }
}
