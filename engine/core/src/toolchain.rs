//! Project command discovery and task selection. Never run --version, source
//! activation scripts or interpolate manifest data into a shell during discovery.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use odex_config::Settings;
use odex_execpolicy::ShellKind;
use odex_protocol::{PermissionMode, Thread};
use serde_json::Value;

use crate::engine::Engine;

const PROGRAMS: &[&str] = &[
    "python", "python3", "py", "uv", "node", "npm", "pnpm", "yarn", "bun", "deno", "git", "cargo", "rustc", "go",
    "dotnet", "java",
];
const MANAGERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];
const VENV: &str = if cfg!(windows) { r".\.venv\Scripts\python.exe" } else { "./.venv/bin/python" };

fn known(name: &str) -> Option<&'static str> {
    PROGRAMS.iter().copied().find(|&p| p.eq_ignore_ascii_case(name))
}

fn numeric_version(s: &str) -> Option<String> {
    let v = s.trim().trim_start_matches('v');
    (v.len() <= 24 && !v.is_empty() && v.split('.').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
        .then(|| v.to_string())
}

fn small_file(file: &Path) -> Option<String> {
    let meta = file.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 128 * 1024 {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(file).ok()?.take(128 * 1024).read_to_string(&mut text).ok()?;
    Some(text)
}

#[derive(Default, Debug)]
struct Project {
    python: bool,
    venv: bool,
    uv: bool,
    cargo: bool,
    go: bool,
    manager: Option<&'static str>,
    pins: Vec<String>,
}

impl Project {
    fn detect(dir: &Path) -> Self {
        let has = |name: &str| dir.join(name).is_file();
        let venv = has(VENV);
        let uv = has("uv.lock");
        let mut p = Self {
            venv,
            uv,
            cargo: has("Cargo.toml"),
            go: has("go.mod"),
            python: venv
                || uv
                || has("pyproject.toml")
                || has("pytest.ini")
                || has("requirements.txt")
                || has("setup.py"),
            ..Default::default()
        };
        for (name, files) in [("python", &[".python-version"][..]), ("node", &[".node-version", ".nvmrc"][..])] {
            if let Some(v) = files.iter().find_map(|f| numeric_version(&small_file(&dir.join(f))?)) {
                p.pins.push(format!("{name}@{v}"));
            }
        }
        let package = dir.join("package.json");
        if let Some(json) = small_file(&package).and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
            if let Some(field) = json["packageManager"].as_str() {
                let (name, version) = field.split_once('@').unwrap_or((field, ""));
                p.manager = MANAGERS.iter().copied().find(|&m| m == name);
                if let (Some(manager), Some(v)) = (p.manager, numeric_version(version.split('+').next().unwrap_or("")))
                {
                    p.pins.push(format!("{manager}@{v}"));
                }
            }
        }
        if p.manager.is_none() {
            p.manager = [
                ("pnpm-lock.yaml", "pnpm"),
                ("bun.lock", "bun"),
                ("bun.lockb", "bun"),
                ("yarn.lock", "yarn"),
                ("package-lock.json", "npm"),
                ("package.json", "npm"),
            ]
            .into_iter()
            .find_map(|(file, manager)| has(file).then_some(manager));
        }
        p
    }

    fn runners(&self) -> Vec<&'static str> {
        [
            self.manager,
            self.cargo.then_some("cargo"),
            self.go.then_some("go"),
            self.python.then_some(if self.uv && !self.venv { "uv" } else { "python" }),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

fn on_path(path: &OsStr) -> BTreeSet<&'static str> {
    let mut programs = BTreeSet::new();
    let suffixes: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat"] } else { &[""] };
    for dir in std::env::split_paths(path).filter(|dir| dir.is_absolute()) {
        if cfg!(windows) && dir.ends_with("WindowsApps") {
            continue; // application execution aliases may launch the Store
        }
        for &name in PROGRAMS {
            if programs.contains(name) {
                continue;
            }
            for ext in suffixes {
                let file = dir.join(format!("{name}{ext}"));
                if !file.is_file() {
                    continue;
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if !file.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0) {
                        continue;
                    }
                }
                programs.insert(name);
                break;
            }
        }
    }
    programs
}

#[derive(Clone, Default)]
struct Tools {
    host: BTreeSet<&'static str>,
    visible: Option<BTreeSet<&'static str>>,
    // Only store indexes into this cache entry's PATH, never accept an
    // executable path or command line printed by a process.
    native_dirs: BTreeMap<&'static str, usize>,
    py_selector: Option<String>,
    working: BTreeSet<&'static str>,
    versions: BTreeMap<&'static str, String>,
}

#[derive(Default)]
pub(crate) struct Cache(Mutex<HashMap<u64, (Instant, Tools)>>);

pub(crate) struct Environment {
    key: u64,
    path: OsString,
    project: Project,
    tools: Tools,
    sandboxed: bool,
}

pub(crate) struct Task {
    pub command: String,
    pub native: Option<Vec<String>>,
}

impl Cache {
    fn save(&self, env: &Environment) {
        let mut entries = self.0.lock().unwrap();
        if entries.len() >= 64 && !entries.contains_key(&env.key) {
            entries.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(300));
            if entries.len() >= 64 {
                entries.clear();
            }
        }
        entries.insert(env.key, (Instant::now(), env.tools.clone()));
    }
}

impl Environment {
    pub fn load(engine: &Engine, t: &Thread, s: &Settings, dir: &Path, sandboxed: bool, refresh: bool) -> Self {
        let path = crate::worktrees::thread_env_vars(engine, t)
            .into_iter()
            .find(|(k, _)| k == "PATH" || (cfg!(windows) && k.eq_ignore_ascii_case("PATH")))
            .map(|(_, v)| OsString::from(v))
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        (
            dir,
            &path,
            &t.environment_id,
            &s.default_shell,
            &s.sandbox.windows_backend,
            sandboxed,
            t.permission_mode.as_str(),
        )
            .hash(&mut hash);
        let key = hash.finish();
        let cached = engine
            .toolchains
            .0
            .lock()
            .unwrap()
            .get(&key)
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(300))
            .map(|(_, v)| v.clone());
        let cold = refresh || cached.is_none();
        let mut env = Self { key, path, project: Project::detect(dir), tools: cached.unwrap_or_default(), sandboxed };
        if cold {
            env.tools.host = on_path(&env.path);
            env.tools.native_dirs.clear();
            env.tools.visible = None;
            env.tools.working.retain(|name| env.tools.host.contains(name));
            env.tools.versions.retain(|name, _| env.tools.host.contains(name));
            engine.toolchains.save(&env);
        }
        env
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        let mut runners = self.project.runners();
        if self.project.venv {
            runners.push(".venv");
        }
        if self.project.uv && !runners.contains(&"uv") {
            runners.push("uv");
        }
        if !runners.is_empty() {
            parts.push(format!("Project {}", runners.join(", ")));
        }
        if !self.project.pins.is_empty() {
            parts.push(format!("pinned {}", self.project.pins.join(", ")));
        }
        let tools = &self.tools;
        let visible = tools.visible.as_ref().unwrap_or(&tools.host);
        let names = visible
            .iter()
            .map(|&name| {
                let v = tools.versions.get(name).map(|v| format!("@{v}")).unwrap_or_default();
                format!("{name}{v}")
            })
            .collect::<Vec<_>>();
        let label = match (self.sandboxed, tools.visible.is_some()) {
            (true, true) => "Sandbox PATH",
            (true, false) => "Host PATH (sandbox visibility unverified)",
            _ => "PATH",
        };
        parts.push(format!("{label} {}", if names.is_empty() { "none detected".into() } else { names.join(", ") }));
        if tools.visible.is_some() && self.sandboxed {
            let hidden = tools.host.difference(visible).copied().collect::<Vec<_>>();
            if !hidden.is_empty() {
                parts.push(format!("host only {}", hidden.join(", ")));
            }
        }
        if !tools.working.is_empty() {
            parts.push(format!("worked here {}", tools.working.iter().copied().collect::<Vec<_>>().join(", ")));
        }
        parts.join(". ")
    }

    pub fn needs_probe(&self, kind: ShellKind) -> bool {
        cfg!(windows) && self.sandboxed && kind == ShellKind::PowerShell && self.tools.visible.is_none()
    }

    // This is an inventory only. Look up the files using the actual sandbox
    // token and PATH, without executing even a single project binary or shim.
    pub async fn inspect(
        &mut self,
        engine: &Engine,
        mut req: odex_sandbox::ExecRequest,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Result<(), String> {
        req.env.retain(|k, _| k.eq_ignore_ascii_case("PATH"));
        req.timeout = Some(Duration::from_secs(4));
        req.max_output_bytes = 8192;
        let names = PROGRAMS.join(" ");
        if cfg!(windows) {
            let system = std::env::var_os("SystemRoot").ok_or("Cannot locate Windows PowerShell")?;
            let ps = PathBuf::from(system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
            let script = format!(
                r#"$PSModuleAutoLoadingPreference='None'
$ErrorActionPreference='Stop'
$paths = $env:PATH.Split(';')
foreach ($name in '{names}'.Split(' ')) {{
    :dirs for ($i=0; $i -lt $paths.Length; $i++) {{
        $dir = $paths[$i].Trim('"')
        if ($dir -notmatch '^[A-Za-z]:\\' -or $dir.TrimEnd('\') -like '*\WindowsApps') {{ continue }}
        foreach ($ext in '.exe','.cmd','.bat') {{
            $file = "$dir\$name$ext"
            if (![IO.File]::Exists($file)) {{ continue }}
            $v = ''
            try {{ $v = [Diagnostics.FileVersionInfo]::GetVersionInfo($file).ProductVersion }} catch {{}}
            if ($v -notmatch '^v?[0-9.]+$') {{ $v = '' }}
            [Console]::WriteLine("$name $i $ext $v")
            break dirs
        }}
    }}
}}
exit 0"#
            );
            req.argv = odex_sandbox::shell_argv(&ps.to_string_lossy(), &script);
        } else {
            req.argv = vec!["/bin/sh".into(), "-c".into(), format!(
                "for name in {names}; do if command -v \"$name\" >/dev/null 2>&1; then printf '%s\\n' \"$name\"; fi; done"
            )];
        }
        let result = odex_sandbox::exec(req, |_| {}, cancel).await.map_err(|e| e.to_string())?;
        if result.exit_code != Some(0) || result.timed_out || result.cancelled {
            return Err("Runtime inventory failed in the current environment".into());
        }
        let mut visible = BTreeSet::new();
        for line in result.stdout.lines() {
            let mut words = line.split_whitespace();
            if let Some(name) = words.next().and_then(known) {
                visible.insert(name);
                if let Some(index) = words.next().and_then(|s| s.parse::<usize>().ok()) {
                    if words.next() == Some(".exe") {
                        self.tools.native_dirs.insert(name, index);
                    }
                }
                // py.exe is a launcher. Its version is not a Python interpreter version.
                if name != "py" {
                    if let Some(version) = words.next().and_then(numeric_version) {
                        self.tools.versions.insert(name, version);
                    }
                }
            }
        }
        self.tools.visible = Some(visible);
        engine.toolchains.save(self);
        Ok(())
    }

    fn python(&self, runner: Option<&str>, kind: ShellKind) -> Vec<String> {
        if runner == Some("uv") || (runner.is_none() && self.project.uv && !self.project.venv) {
            return vec!["uv".into(), "run".into(), "--no-sync".into(), "python".into()];
        }
        if self.project.venv {
            return vec![if kind.is_posix() { VENV.replace('\\', "/") } else { VENV.to_owned() }];
        }
        let names = if cfg!(windows) { ["python", "python3", "py"] } else { ["python3", "python", "py"] };
        let find = |set: &BTreeSet<&'static str>| names.iter().copied().find(|p| set.contains(p));
        let name = find(&self.tools.working)
            // A visible Windows launcher need not have a usable interpreter.
            .or_else(|| self.tools.visible.as_ref().and_then(find).filter(|&name| name != "py"))
            .or_else(|| find(&self.tools.host))
            .unwrap_or(names[0]);
        if name == "py" {
            vec!["py".into(), self.tools.py_selector.clone().unwrap_or_else(|| "-3".into())]
        } else {
            vec![name.into()]
        }
    }

    pub fn task(&self, args: &Value, kind: ShellKind) -> Result<Task, String> {
        let task = args["task"].as_str().unwrap_or_default();
        let mut runner = args["runner"].as_str();
        let project = &self.project;
        if runner.is_none() && matches!(task, "build" | "test") {
            let runners = project.runners();
            if runners.len() != 1 {
                return Err(
                    "Choose a runner or set workdir to a single project. Use project_tools to inspect it.".into()
                );
            }
            runner = Some(runners[0]);
        }
        if runner.is_none() && task == "script" {
            runner = project.manager;
        }
        let extra = args["args"].as_array().map(Vec::as_slice).unwrap_or_default();
        let mut argv = match (task, runner) {
            ("python", None | Some("python" | "uv")) => self.python(runner, kind),
            ("node", None) => vec!["node".into()],
            ("build" | "test", Some("python" | "uv")) => {
                let mut argv = self.python(runner, kind);
                argv.extend(["-m".into(), if task == "build" { "build".into() } else { "pytest".into() }]);
                argv
            }
            ("build" | "test", Some(r @ ("go" | "cargo"))) => vec![r.into(), task.into()],
            ("build" | "test" | "script", Some(m)) if MANAGERS.contains(&m) => {
                let name = if task == "script" { args["script"].as_str().unwrap_or_default() } else { task };
                if name.is_empty()
                    || name.starts_with('-')
                    || !name.chars().all(|c| c.is_ascii_alphanumeric() || "-_:./".contains(c))
                {
                    return Err("Provide a package script name, e.g. lint or test:unit.".into());
                }
                let mut argv = vec![m.into(), "run".into(), name.into()];
                if m == "npm" && !extra.is_empty() {
                    argv.push("--".into());
                }
                argv
            }
            _ => return Err("Choose a compatible runner for this task. Use project_tools to check the workdir.".into()),
        };
        for value in extra {
            argv.push(value.as_str().ok_or("Each task argument must be a string")?.to_owned());
        }
        // Windows PowerShell 5 drops empty native arguments and can lose embedded
        // quotes. Use the literal argv for known executables, never batch shims.
        let native = cfg!(windows) && kind == ShellKind::PowerShell && !MANAGERS.contains(&argv[0].as_str());
        if native && !argv[0].ends_with(".exe") {
            let name = &argv[0];
            let exe = format!("{name}.exe");
            // PowerShell searches PATH inside the AppContainer. Native spawning
            // resolves on the host, where an earlier installation can be visible.
            // Keep the sandbox's selection and show that exact path for approval.
            argv[0] = self
                .tools
                .native_dirs
                .get(name.as_str())
                .and_then(|&i| self.path.to_str()?.split(';').nth(i))
                .map(|dir| Path::new(dir.trim_matches('"')).join(&exe))
                .filter(|path| path.is_absolute() && path.is_file())
                .and_then(|path| path.into_os_string().into_string().ok())
                .unwrap_or(exe);
        }
        Ok(Task { command: quote_command(&argv, kind)?, native: native.then_some(argv) })
    }

    pub fn observe(&mut self, engine: &Engine, command: &Invocation, output: &str, missing: bool) {
        let name = command.name;
        if missing {
            if name == "py" {
                self.tools.py_selector = None;
            }
            self.tools.working.remove(name);
            self.tools.native_dirs.remove(name);
            self.tools.versions.remove(name);
            if let Some(visible) = &mut self.tools.visible {
                visible.remove(name);
            }
        } else {
            self.tools.working.insert(name);
            if name == "py" {
                self.tools.py_selector.clone_from(&command.py_selector);
            }
            if let Some(visible) = &mut self.tools.visible {
                visible.insert(name);
            }
            if command.version {
                if let Some(v) =
                    output.lines().next().and_then(|line| line.split_whitespace().take(4).find_map(numeric_version))
                {
                    self.tools.versions.insert(name, v);
                }
            }
        }
        engine.toolchains.save(self);
    }

    pub fn host_has(&self, name: &str) -> bool {
        self.tools.host.contains(name) || (name == "py" && self.tools.host.contains("python"))
    }
}

/// Only simple, single-program invocations can provide cache evidence. Never
/// promote an arbitrary path, argument, output or shell fragment to a new command.
pub(crate) struct Invocation {
    pub name: &'static str,
    version: bool,
    py_selector: Option<String>,
    pub on_path: bool,
}

pub(crate) fn invocation(command: &str, kind: ShellKind) -> Option<Invocation> {
    let cmds = odex_execpolicy::split_commands(command, kind)?;
    let [argv] = cmds.as_slice() else { return None };
    let program = argv.first()?;
    let file = program.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    let name = known(file.strip_suffix(".exe").or_else(|| file.strip_suffix(".cmd")).unwrap_or(&file))?;
    let py_selector = argv
        .get(1)
        .filter(|s| name == "py" && (s.as_str() == "-3" || s.starts_with("-3.")))
        .and_then(|s| numeric_version(&s[1..]))
        .map(|v| format!("-{v}"));
    let args = &argv[1 + usize::from(py_selector.is_some())..];
    let version = args.len() == 1 && matches!(args[0].as_str(), "--version" | "-V");
    let system_launcher = cfg!(windows)
        && name == "py"
        && std::env::var_os("SystemRoot")
            .is_some_and(|root| PathBuf::from(root).join("py.exe").to_string_lossy().eq_ignore_ascii_case(program));
    Some(Invocation { name, version, py_selector, on_path: system_launcher || !program.contains(['/', '\\']) })
}

impl Invocation {
    pub fn missing(&self, output: &str, code: Option<i32>) -> bool {
        if code == Some(0) || code.is_none() {
            return false;
        }
        let first = output.trim_start().lines().next().unwrap_or("").to_ascii_lowercase();
        let name = self.name;
        missing_dll(code, output)
            || (name == "py"
                && (first.contains("no installed python found") || first.contains("no suitable python runtime found")))
            || (name.starts_with("python") && first.starts_with("python was not found"))
            || (first.contains(name)
                && (first.contains("is not recognized")
                    || first.contains("command not found")
                    || first.contains(": not found")
                    || first.contains("is not recognised")))
    }
}

// A Windows process can exit before main when its DLLs are inaccessible.
pub(crate) fn missing_dll(code: Option<i32>, output: &str) -> bool {
    const STATUS_DLL_NOT_FOUND: i32 = 0xC000_0135_u32 as i32;
    cfg!(windows) && code == Some(STATUS_DLL_NOT_FOUND) && output.trim().is_empty()
}

fn quote_command(argv: &[String], kind: ShellKind) -> Result<String, String> {
    let mut parts = Vec::new();
    for arg in argv {
        if arg.contains(['\0', '\r', '\n']) {
            return Err("A task argument must be a single line without NUL bytes.".into());
        }
        if (kind == ShellKind::Cmd || (cfg!(windows) && MANAGERS.contains(&argv[0].as_str())))
            && arg.contains(['%', '!', '^', '"', '&', '|', '<', '>', '(', ')'])
        {
            return Err(
                "Cannot safely pass this argument to a Windows batch file. Use shell with explicit quoting.".into()
            );
        }
        if !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || "._-/:".contains(c)) {
            parts.push(arg.to_string());
        } else if kind == ShellKind::PowerShell {
            // PowerShell accepts smart quotes as string delimiters too.
            if arg.contains(['‘', '’', '‚', '‛', '“', '”', '„', '‟']) {
                return Err("Use straight quotes for a PowerShell task.".into());
            }
            parts.push(format!("'{}'", arg.replace('\'', "''")));
        } else if kind == ShellKind::Cmd {
            parts.push(format!("\"{arg}\""));
        } else {
            parts.push(format!("'{}'", arg.replace('\'', "'\\''")));
        }
    }
    let mut command = parts.join(" ");
    if kind == ShellKind::PowerShell && command.starts_with('\'') {
        command.insert_str(0, "& ");
    }
    if odex_execpolicy::split_commands(&command, kind).as_deref() != Some(&[argv.to_vec()]) {
        return Err(
            "Cannot represent these task arguments in the configured shell. Use shell with explicit quoting.".into()
        );
    }
    Ok(command)
}

pub(crate) fn prompt(engine: &Engine, t: &Thread, s: &Settings) -> String {
    let env =
        Environment::load(engine, t, s, Path::new(&t.cwd), t.permission_mode != PermissionMode::FullAccess, false);
    format!("\n{}\n", env.summary())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn env(dir: &Path) -> Environment {
        Environment {
            key: 1,
            path: OsString::new(),
            project: Project::detect(dir),
            tools: Tools::default(),
            sandboxed: true,
        }
    }

    #[test]
    fn manager_and_project_pins_are_data_only() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("bun.lock"), "").unwrap();
        std::fs::write(dir.join(".nvmrc"), "v24.1.2\n").unwrap();
        std::fs::write(dir.join(".python-version"), "3.13\nunexpected").unwrap();
        std::fs::write(dir.join("package.json"), r#"{"packageManager":"pnpm@9.2.1+sha512.xxx"}"#).unwrap();
        let tools = env(dir);
        assert!(tools.summary().contains("node@24.1.2"));
        assert!(tools.summary().contains("pnpm@9.2.1"));
        assert!(!tools.summary().contains("unexpected"));
        assert_eq!(tools.task(&json!({"task":"build"}), ShellKind::Bash).unwrap().command, "pnpm run build");
        std::fs::write(dir.join("package.json"), r#"{"packageManager":"npm; echo unsafe"}"#).unwrap();
        assert_eq!(env(dir).project.manager, Some("bun"));
        let args = json!({"task":"script","script":"lint:fix","args":["a b.ts"],"runner":"npm"});
        assert_eq!(tools.task(&args, ShellKind::PowerShell).unwrap().command, "npm run lint:fix -- 'a b.ts'");
        assert!(tools.task(&json!({"task":"script","script":"lint; echo x"}), ShellKind::Bash).is_err());
    }

    #[test]
    fn venv_beats_uv_and_mixed_projects_require_a_runner() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("uv.lock"), "").unwrap();
        let tools = env(dir);
        let test = json!({"task":"test"});
        assert_eq!(tools.task(&test, ShellKind::Bash).unwrap().command, "uv run --no-sync python -m pytest");
        let venv = dir.join(VENV);
        std::fs::create_dir_all(venv.parent().unwrap()).unwrap();
        std::fs::write(venv, "").unwrap();
        let tools = env(dir);
        let task = tools.task(&test, ShellKind::PowerShell).unwrap();
        assert!(task.command.contains(".venv") && task.command.ends_with(" -m pytest"));
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        assert!(env(dir).task(&test, ShellKind::Bash).is_err());
        let explicit = json!({"task":"test","runner":"cargo","args":["--locked"]});
        assert_eq!(env(dir).task(&explicit, ShellKind::Bash).unwrap().command, "cargo test --locked");
    }

    #[test]
    fn literal_arguments_round_trip_and_cmd_rejects_expansion() {
        let args = vec!["python".into(), "O'Brien $file & me.py".into(), "x;echo $(value)".into(), "🪐".into()];
        for kind in [ShellKind::PowerShell, ShellKind::Bash, ShellKind::Sh] {
            let command = quote_command(&args, kind).unwrap();
            assert_eq!(odex_execpolicy::split_commands(&command, kind), Some(vec![args.clone()]));
        }
        assert!(quote_command(&args, ShellKind::Cmd).is_err());
        assert!(quote_command(&["node".into(), "%PATH%".into()], ShellKind::Cmd).is_err());
        assert!(quote_command(&["node".into(), "a’b".into()], ShellKind::PowerShell).is_err());
        assert!(quote_command(&["node".into(), "x\nfoo".into()], ShellKind::Bash).is_err());
    }

    #[test]
    fn launcher_failure_is_distinct_from_script_failure() {
        let ps = ShellKind::PowerShell;
        let py = invocation(r"& 'C:\Windows\py.exe' -3.13 --version", ps).unwrap();
        assert_eq!(py.py_selector.as_deref(), Some("-3.13"));
        assert!(py.version);
        assert!(py.missing("No installed Python found!\r\n", Some(1)));
        assert!(!py.missing("Traceback: missing dependency", Some(1)));
        assert!(!py.missing("No installed Python found!", Some(0)));
        let python = invocation("python --version", ps).unwrap();
        assert!(python.on_path && python.version);
        assert!(python.missing("python : The term 'python' is not recognized", Some(1)));
        assert!(!python.missing("ModuleNotFoundError: No module named 'pytest'", Some(1)));
        assert!(invocation("python --version; node -v", ps).is_none());
    }

    #[test]
    fn working_interpreter_is_preferred_without_replaying_arguments() {
        let tmp = tempfile::tempdir().unwrap();
        let mut e = env(tmp.path());
        e.tools.host.extend(["python", "python3"]);
        e.tools.working.insert("python3");
        assert_eq!(e.python(None, ShellKind::Bash), ["python3"]);
        e.tools.working.clear();
        e.tools.visible = Some(["python"].into_iter().collect());
        assert_eq!(e.python(None, ShellKind::Bash), ["python"]);
        assert!(e.summary().contains("host only python3"));
    }
}
