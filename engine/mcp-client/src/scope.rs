//! What an MCP server is for, and when its tools are offered to the model.
//!
//! A model that sees forty Roblox Studio tools on every request reaches for them in tasks that
//! have nothing to do with Roblox. So a server can have a **scope**: a purpose, keywords and
//! project files that mark a task as being about its job. A scoped server is loaded *on demand*:
//! its tools are left out of the request until the thread's task matches (a keyword in a message,
//! a telltale file in the project folder) or the model asks for them through `search_tools`.
//!
//! The scope comes from the server's config (`purpose`, `keywords`, `project_files`,
//! `activation`). Well-known single-purpose servers are recognized by name or command, so they are
//! scoped without any configuration.

use std::path::Path;

use odex_protocol::config_types::McpServerToml;

/// Where a server's scope came from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ScopeSource {
    /// The server has no scope: its tools are always offered.
    #[default]
    None,
    /// Recognized as a well-known server.
    Builtin,
    /// Set in the server's config.
    Config,
}

impl ScopeSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ScopeSource::None => "none",
            ScopeSource::Builtin => "builtin",
            ScopeSource::Config => "config",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scope {
    pub purpose: Option<String>,
    pub keywords: Vec<String>,
    pub project_files: Vec<String>,
    /// The tools are offered only once the thread's task matches.
    pub on_demand: bool,
    pub source: ScopeSource,
}

struct Known {
    /// A token of the server's name, command, arguments or URL that identifies it. A trailing
    /// `*` matches any token with that prefix.
    detect: &'static [&'static str],
    purpose: &'static str,
    keywords: &'static [&'static str],
    project_files: &'static [&'static str],
}

const REVERSING: &[&str] = &[
    "reverse engineer",
    "reverse engineering",
    "reverse-engineer",
    "reverse-engineering",
    "reversing",
    "disassemble",
    "disassembly",
    "disassembler",
    "decompile",
    "decompiled",
    "decompiler",
    "decompilation",
    "pseudocode",
    "binary analysis",
    "malware analysis",
    "xref",
    "xrefs",
];

/// Single-purpose servers recognized without configuration.
const KNOWN: &[Known] = &[
    Known {
        detect: &["roblox*", "rbx", "rbxstudio", "studiomcp"],
        purpose: "Roblox game development in Roblox Studio (Luau scripts, instances, assets, play-testing)",
        keywords: &["roblox", "roblox studio", "rbxl", "rbxlx", "rbxm", "luau", "rojo", "robux"],
        project_files: &["*.rbxl", "*.rbxlx", "default.project.json", "*.project.json", "wally.toml"],
    },
    Known {
        detect: &["ida", "idapro", "idamcp", "idalib", "idapython"],
        purpose: "Reverse engineering binaries in IDA Pro (disassembly, decompilation, functions, cross-references)",
        keywords: &["ida", "ida pro", "idapython", "hex-rays", "hexrays", "idb", "i64"],
        project_files: &["*.i64", "*.idb"],
    },
    Known {
        detect: &["ghidra*"],
        purpose: "Reverse engineering binaries in Ghidra (disassembly, decompilation, functions, cross-references)",
        keywords: &["ghidra"],
        project_files: &["*.gpr"],
    },
    Known {
        detect: &["binja", "binaryninja", "binary_ninja"],
        purpose: "Reverse engineering binaries in Binary Ninja (disassembly, decompilation, cross-references)",
        keywords: &["binary ninja", "binja"],
        project_files: &["*.bndb"],
    },
    Known {
        detect: &["blender*"],
        purpose: "3D modeling, scenes and rendering in Blender",
        keywords: &["blender", ".blend"],
        project_files: &["*.blend"],
    },
    Known {
        detect: &["unity", "unitymcp", "unity3d"],
        purpose: "Game development in the Unity editor (scenes, GameObjects, prefabs, C# scripts)",
        keywords: &["unity", "unity editor", "gameobject", "prefab"],
        project_files: &["ProjectSettings", "*.unity"],
    },
    Known {
        detect: &["unreal*", "ue5", "ue4"],
        purpose: "Game development in Unreal Engine (levels, actors, Blueprints)",
        keywords: &["unreal", "unreal engine", "ue5", "ue4"],
        project_files: &["*.uproject"],
    },
    Known {
        detect: &["godot*"],
        purpose: "Game development in the Godot editor (scenes, nodes, GDScript)",
        keywords: &["godot", "gdscript"],
        project_files: &["project.godot"],
    },
    Known {
        detect: &["figma*"],
        purpose: "Reading designs, components and styles from Figma",
        keywords: &["figma"],
        project_files: &[],
    },
];

fn is_reversing(k: &Known) -> bool {
    k.purpose.starts_with("Reverse engineering")
}

/// Lowercased alphanumeric runs of a string (`ida-nexus` → `ida`, `nexus`).
fn tokens(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).map(str::to_lowercase).collect()
}

fn known_for(name: &str, cfg: &McpServerToml) -> Option<&'static Known> {
    let mut toks = tokens(name);
    if let Some(c) = &cfg.command {
        toks.extend(tokens(c));
    }
    for a in &cfg.args {
        toks.extend(tokens(a));
    }
    if let Some(u) = &cfg.url {
        toks.extend(tokens(u));
    }
    KNOWN.iter().find(|k| {
        k.detect.iter().any(|d| match d.strip_suffix('*') {
            Some(prefix) => toks.iter().any(|t| t.starts_with(prefix)),
            None => toks.iter().any(|t| t == d),
        })
    })
}

fn clean(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for k in list {
        let k = k.trim();
        if !k.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(k)) {
            out.push(k.to_string());
        }
    }
    out
}

/// The scope of a server: its config, completed from the table of well-known servers.
pub fn resolve(name: &str, cfg: &McpServerToml) -> Scope {
    let known = known_for(name, cfg);
    let cfg_purpose = cfg.purpose.as_deref().map(str::trim).filter(|p| !p.is_empty());
    let cfg_keywords = clean(&cfg.keywords);
    let cfg_files = clean(&cfg.project_files);
    let from_config = cfg_purpose.is_some() || !cfg_keywords.is_empty() || !cfg_files.is_empty();
    let purpose = cfg_purpose.map(str::to_string).or_else(|| known.map(|k| k.purpose.to_string()));
    let keywords = if !cfg_keywords.is_empty() {
        cfg_keywords
    } else {
        known
            .map(|k| {
                let mut v: Vec<String> = k.keywords.iter().map(|s| s.to_string()).collect();
                if is_reversing(k) {
                    v.extend(REVERSING.iter().map(|s| s.to_string()));
                }
                v
            })
            .unwrap_or_default()
    };
    let project_files = if !cfg_files.is_empty() {
        cfg_files
    } else {
        known.map(|k| k.project_files.iter().map(|s| s.to_string()).collect()).unwrap_or_default()
    };
    let scoped = purpose.is_some() || !keywords.is_empty() || !project_files.is_empty();
    let on_demand = match cfg.activation.as_deref().map(str::trim) {
        Some("always") => false,
        Some("on_demand") | Some("on-demand") | Some("ondemand") => true,
        _ => scoped,
    };
    let source = if from_config {
        ScopeSource::Config
    } else if known.is_some() {
        ScopeSource::Builtin
    } else {
        ScopeSource::None
    };
    Scope { purpose, keywords, project_files, on_demand, source }
}

/// `needle` occurs in `hay` as a whole word or phrase (both already lowercased). An edge of the
/// needle that is a letter or digit must not touch another letter or digit, so `ida` is found in
/// "open it in IDA." and not in "validate".
fn contains_phrase(hay: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let first_alnum = needle.chars().next().is_some_and(char::is_alphanumeric);
    let last_alnum = needle.chars().next_back().is_some_and(char::is_alphanumeric);
    let mut from = 0;
    while let Some(i) = hay[from..].find(needle) {
        let start = from + i;
        let end = start + needle.len();
        let before_ok = !first_alnum || !hay[..start].chars().next_back().is_some_and(char::is_alphanumeric);
        let after_ok = !last_alnum || !hay[end..].chars().next().is_some_and(char::is_alphanumeric);
        if before_ok && after_ok {
            return true;
        }
        from = start + hay[start..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// The words that name a server: `roblox-studio` → `roblox-studio`, `roblox studio`.
fn name_phrases(server: &str) -> Vec<String> {
    let lower = server.to_lowercase();
    let spaced: String = lower.chars().map(|c| if c == '-' || c == '_' { ' ' } else { c }).collect();
    let mut v = vec![lower.clone()];
    if spaced != lower {
        v.push(spaced);
    }
    v
}

/// The keyword (or server name) of `scope` that `text` mentions, if any.
pub fn text_match(scope: &Scope, server: &str, text: &str) -> Option<String> {
    let hay = text.to_lowercase();
    for k in &scope.keywords {
        if contains_phrase(&hay, &k.to_lowercase()) {
            return Some(k.clone());
        }
    }
    // a name of one or two letters is not a word to listen for
    if server.chars().count() >= 3 {
        for n in name_phrases(server) {
            if contains_phrase(&hay, &n) {
                return Some(server.to_string());
            }
        }
    }
    None
}

/// `*` wildcard match, case-insensitive (`*.rbxl`, `default.project.json`).
fn wild(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    let (mut pi, mut ni) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ni < n.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if pi < p.len() && p[pi] == n[ni] {
            pi += 1;
            ni += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// The first entry of `dir` (files and folders, not recursive) that one of the scope's
/// `project_files` patterns matches.
pub fn files_match(scope: &Scope, dir: &Path) -> Option<String> {
    if scope.project_files.is_empty() {
        return None;
    }
    let rd = std::fs::read_dir(dir).ok()?;
    for e in rd.flatten().take(4000) {
        let name = e.file_name().to_string_lossy().to_string();
        if scope.project_files.iter().any(|p| wild(p, &name)) {
            return Some(name);
        }
    }
    None
}

/// How well a `search_tools` query fits a server's scope (0 = not at all).
pub fn query_score(scope: &Scope, server: &str, query: &str) -> usize {
    let q = query.to_lowercase();
    let mut score = 0;
    if text_match(scope, server, &q).is_some() {
        score += 30;
    }
    let hay = format!("{} {}", server, scope.purpose.clone().unwrap_or_default()).to_lowercase();
    for w in q.split_whitespace().filter(|w| w.chars().count() >= 3) {
        if contains_phrase(&hay, w) {
            score += 10;
        }
    }
    score
}

/// Does a tool with this name only read? Used for servers that do not mark their tools: the
/// name starts with a reading verb and holds no verb that changes something.
pub fn reads_only(tool: &str) -> bool {
    const READS: [&str; 22] = [
        "get",
        "list",
        "search",
        "find",
        "read",
        "fetch",
        "query",
        "describe",
        "show",
        "view",
        "inspect",
        "count",
        "check",
        "status",
        "lookup",
        "browse",
        "summarize",
        "preview",
        "stat",
        "ls",
        "cat",
        "whoami",
    ];
    const WRITES: [&str; 30] = [
        "create", "add", "update", "delete", "remove", "send", "post", "write", "edit", "set", "put", "patch", "move",
        "rename", "upload", "insert", "append", "reply", "forward", "archive", "trash", "run", "execute", "exec",
        "start", "stop", "kill", "install", "publish", "merge",
    ];
    let words: Vec<String> = tool
        .split(|c: char| !c.is_ascii_alphanumeric())
        .flat_map(|part| {
            // camelCase parts count as words too
            let mut out = Vec::new();
            let mut cur = String::new();
            for ch in part.chars() {
                if ch.is_ascii_uppercase() && !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                cur.push(ch.to_ascii_lowercase());
            }
            if !cur.is_empty() {
                out.push(cur);
            }
            out
        })
        .collect();
    words.first().is_some_and(|w| READS.contains(&w.as_str())) && !words.iter().any(|w| WRITES.contains(&w.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stdio(command: &str, args: &[&str]) -> McpServerToml {
        McpServerToml {
            command: Some(command.into()),
            args: args.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn well_known_servers_are_scoped_without_config() {
        let ida = resolve("ida", &stdio("uvx", &["ida-nexus", "mcp", "--agent=odex"]));
        assert!(ida.on_demand);
        assert_eq!(ida.source, ScopeSource::Builtin);
        assert!(ida.purpose.as_deref().unwrap().contains("IDA Pro"));
        assert!(ida.keywords.iter().any(|k| k == "decompile"));

        let rbx = resolve("roblox-studio", &stdio("cmd.exe", &["/c", "%LOCALAPPDATA%\\Roblox\\mcp.bat"]));
        assert!(rbx.on_demand);
        assert!(rbx.purpose.as_deref().unwrap().contains("Roblox"));
        // recognized by the command alone, whatever the server is called
        let mac = resolve("studio", &stdio("/Applications/RobloxStudio.app/Contents/MacOS/StudioMCP", &[]));
        assert!(mac.on_demand && mac.source == ScopeSource::Builtin);
    }

    #[test]
    fn other_servers_stay_always_on() {
        let fs = resolve("filesystem", &stdio("npx", &["-y", "@modelcontextprotocol/server-filesystem", "."]));
        assert_eq!(fs, Scope::default());
        // "ida" inside other words is not IDA
        let v = resolve("validator", &stdio("node", &["candidate.js", "--idaho"]));
        assert!(!v.on_demand && v.source == ScopeSource::None);
    }

    #[test]
    fn config_overrides_and_activation() {
        let cfg = McpServerToml {
            purpose: Some("Looking up our internal API docs".into()),
            keywords: vec!["api docs".into(), " ".into(), "API Docs".into()],
            ..stdio("docs-mcp", &[])
        };
        let s = resolve("docs", &cfg);
        assert!(s.on_demand);
        assert_eq!(s.source, ScopeSource::Config);
        assert_eq!(s.keywords, vec!["api docs".to_string()]);

        let always = McpServerToml { activation: Some("always".into()), ..stdio("uvx", &["ida-nexus"]) };
        let s = resolve("ida", &always);
        assert!(!s.on_demand, "activation = always wins over the built-in scope");
        assert!(s.purpose.is_some(), "the purpose is still known, for the prompt");

        let forced = McpServerToml { activation: Some("on_demand".into()), ..stdio("npx", &["github-mcp"]) };
        assert!(resolve("github", &forced).on_demand);
    }

    #[test]
    fn keywords_match_whole_words_only() {
        let ida = resolve("ida", &stdio("uvx", &["ida-nexus"]));
        for yes in [
            "Open the binary in IDA and rename sub_401000",
            "can you decompile this function?",
            "Reverse engineer the license check",
            "load crackme.i64",
            "use ida.",
        ] {
            assert!(text_match(&ida, "ida", yes).is_some(), "{yes}");
        }
        for no in [
            "validate the form input",
            "the candidate list is wrong",
            "fix the Idaho tax table",
            "add a sidebar to the React app",
            "refactor parse_args and run the tests",
        ] {
            assert!(text_match(&ida, "ida", no).is_none(), "{no}");
        }
        let rbx = resolve("roblox-studio", &stdio("cmd.exe", &["/c", "Roblox\\mcp.bat"]));
        assert!(text_match(&rbx, "roblox-studio", "make the sword deal more damage in my Roblox game").is_some());
        assert!(text_match(&rbx, "roblox-studio", "write a Luau module for inventory").is_some());
        assert!(text_match(&rbx, "roblox-studio", "use roblox studio to test it").is_some());
        assert!(text_match(&rbx, "roblox-studio", "open Visual Studio and build the solution").is_none());
        assert!(text_match(&rbx, "roblox-studio", "fix the failing pytest in tests/test_api.py").is_none());
    }

    #[test]
    fn project_files_mark_a_folder() {
        let rbx = resolve("roblox-studio", &stdio("cmd.exe", &["/c", "Roblox\\mcp.bat"]));
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("README.md"), "x").unwrap();
        assert_eq!(files_match(&rbx, d.path()), None);
        std::fs::write(d.path().join("default.project.json"), "{}").unwrap();
        assert_eq!(files_match(&rbx, d.path()).as_deref(), Some("default.project.json"));
        assert!(wild("*.RBXL", "Place.rbxl") && wild("a*b*c", "aXXbYYc") && !wild("*.rbxl", "place.rbxlx"));
    }

    #[test]
    fn search_queries_find_a_scoped_server() {
        let rbx = resolve("roblox-studio", &stdio("cmd.exe", &["/c", "Roblox\\mcp.bat"]));
        assert!(query_score(&rbx, "roblox-studio", "roblox") > 0);
        assert!(query_score(&rbx, "roblox-studio", "luau scripts") > 0);
        assert_eq!(query_score(&rbx, "roblox-studio", "github pull request"), 0);
    }
}
