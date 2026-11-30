//! Checks that hold for every Linux sandbox backend. Included by `linux.rs` (the machine's
//! default: bubblewrap when it works) and `linux_landlock.rs` (the Landlock fallback forced).
//!
//! The including file provides `setup()`, called before the first sandbox use.

use std::path::{Path, PathBuf};
use std::time::Duration;

use odex_sandbox::{exec, status, Backend, ExecOutput, ExecRequest, SandboxPolicy};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

struct Dirs {
    root: TempDir,
    sibling: TempDir,
    temp: TempDir,
}

impl Dirs {
    fn new() -> Dirs {
        // Not under /tmp: bubblewrap gives the sandbox a private /tmp, which would hide the
        // sibling folder instead of showing it read-only.
        let base = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
        let dir = |prefix: &str| tempfile::Builder::new().prefix(prefix).tempdir_in(base).unwrap();
        Dirs { root: dir("odex-sb-root"), sibling: dir("odex-sb-sibling"), temp: dir("odex-sb-tmp") }
    }

    fn workspace(&self, network: bool) -> SandboxPolicy {
        SandboxPolicy::WorkspaceWrite { writable_roots: vec![self.root.path().to_path_buf()], network }
    }

    fn req(&self, command: &str, policy: SandboxPolicy) -> ExecRequest {
        ExecRequest {
            argv: vec!["sh".into(), "-c".into(), command.into()],
            cwd: self.root.path().to_path_buf(),
            policy,
            timeout: Some(Duration::from_secs(60)),
            sandbox_temp: Some(self.temp.path().to_path_buf()),
            ..Default::default()
        }
    }
}

async fn run(req: ExecRequest) -> ExecOutput {
    exec(req, |_| {}, CancellationToken::new()).await.expect("exec")
}

/// The backend in use, or `None` (with a note) when this machine has no usable one or, for the
/// forced-Landlock run, when its kernel is too old.
fn backend() -> Option<String> {
    super::setup();
    let s = status(Backend::Auto, "workspace-write");
    if !s.available {
        eprintln!("skipped: no sandbox backend here ({})", s.warning.unwrap_or_default());
        return None;
    }
    if let Some(wanted) = super::EXPECT_BACKEND {
        assert_eq!(s.backend, wanted, "{s:?}");
    }
    Some(s.backend)
}

fn q(p: &Path) -> String {
    format!("'{}'", p.display())
}

#[tokio::test]
async fn writes_stay_inside_the_roots() {
    let Some(backend) = backend() else { return };
    let d = Dirs::new();
    let (root, sibling) = (d.root.path(), d.sibling.path());

    // new files, existing files in subfolders, and the private temp dir are writable
    std::fs::create_dir(root.join("sub")).unwrap();
    std::fs::write(root.join("sub/old.txt"), "old").unwrap();
    let out = run(d.req(
        "echo in > inside.txt && echo new > sub/old.txt && mkdir made && echo t > \"$TMPDIR/t.txt\" && mv inside.txt made/ && echo ok",
        d.workspace(false),
    ))
    .await;
    assert_eq!(out.exit_code, Some(0), "{backend}: {out:?}");
    assert!(out.sandboxed && !out.sandbox_denied);
    assert_eq!(std::fs::read_to_string(root.join("made/inside.txt")).unwrap().trim(), "in");
    assert_eq!(std::fs::read_to_string(root.join("sub/old.txt")).unwrap().trim(), "new");
    assert!(d.temp.path().join("t.txt").exists());

    // every way of changing a folder that was not granted is refused
    let victim = sibling.join("victim.txt");
    std::fs::write(&victim, "keep me").unwrap();
    std::fs::write(root.join("mine.txt"), "mine").unwrap();
    let attempts: Vec<(&str, String)> = vec![
        ("create a file", format!("echo x > {}", q(&sibling.join("outside.txt")))),
        ("overwrite a file", format!("echo x > {}", q(&victim))),
        ("append to a file", format!("echo x >> {}", q(&victim))),
        ("truncate a file", format!("truncate -s 0 {}", q(&victim))),
        ("delete a file", format!("rm -f {}", q(&victim))),
        ("make a folder", format!("mkdir {}", q(&sibling.join("dir")))),
        ("make a symlink", format!("ln -s /etc/passwd {}", q(&sibling.join("link")))),
        ("move a file out", format!("mv mine.txt {}", q(&sibling.join("mine.txt")))),
        ("move a file in", format!("mv {} stolen.txt", q(&victim))),
        ("hard-link a file out", format!("ln mine.txt {}", q(&sibling.join("hard.txt")))),
        ("write from a child process", format!("sh -c \"sh -c 'echo x > {}'\"", sibling.join("nested.txt").display())),
    ];
    for (what, command) in &attempts {
        let out = run(d.req(command, d.workspace(false))).await;
        assert_ne!(out.exit_code, Some(0), "{backend}: could {what}: {out:?}");
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me", "{backend}: {what} changed the file");
    }
    let left: Vec<String> =
        std::fs::read_dir(sibling).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(left, ["victim.txt"], "{backend}: nothing was added to the other folder");
    // (`mv` may fall back to copying a readable file in; what matters is that the original stays)
    assert!(root.join("mine.txt").exists() && victim.exists());
    // the failure is recognised as the sandbox's doing
    let out = run(d.req(&format!("echo x > {}", q(&sibling.join("outside.txt"))), d.workspace(false))).await;
    assert!(out.sandbox_denied, "{backend}: {out:?}");

    // /dev/null still takes writes; reading outside the roots is allowed
    let out = run(d.req(&format!("echo x > /dev/null && cat {}", q(&victim)), d.workspace(false))).await;
    assert_eq!((out.exit_code, out.stdout.trim()), (Some(0), "keep me"), "{backend}: {out:?}");

    // without a sandbox the same write works
    let outside = sibling.join("outside.txt");
    let out = run(d.req(&format!("echo x > {}", q(&outside)), SandboxPolicy::FullAccess)).await;
    assert_eq!(out.exit_code, Some(0), "{out:?}");
    assert!(outside.exists() && !out.sandboxed);
}

#[tokio::test]
async fn read_only_allows_reading_and_nothing_else() {
    let Some(backend) = backend() else { return };
    let d = Dirs::new();
    std::fs::write(d.root.path().join("readme.txt"), "readable").unwrap();
    let out = run(d.req("cat readme.txt && echo x > /dev/null", SandboxPolicy::ReadOnly)).await;
    assert_eq!((out.exit_code, out.stdout.trim()), (Some(0), "readable"), "{backend}: {out:?}");

    let out = run(d.req("echo x > inside.txt", SandboxPolicy::ReadOnly)).await;
    assert_ne!(out.exit_code, Some(0), "{backend}: {out:?}");
    assert!(out.sandbox_denied, "{backend}: {out:?}");
    assert!(!d.root.path().join("inside.txt").exists());
    let out = run(d.req("rm -f readme.txt", SandboxPolicy::ReadOnly)).await;
    assert_ne!(out.exit_code, Some(0), "{backend}: {out:?}");
    assert!(d.root.path().join("readme.txt").exists());
    // the private temp dir is the one writable place
    let out = run(d.req("echo t > \"$TMPDIR/t.txt\"", SandboxPolicy::ReadOnly)).await;
    assert_eq!(out.exit_code, Some(0), "{backend}: {out:?}");
    assert!(d.temp.path().join("t.txt").exists());
}

#[tokio::test]
async fn network_is_blocked_unless_allowed() {
    let Some(backend) = backend() else { return };
    let d = Dirs::new();
    // something to connect to that needs no network outside this machine
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let connect = format!("bash -c 'exec 3<>/dev/tcp/127.0.0.1/{port} && echo connected'");

    let isolated = status(Backend::Auto, "workspace-write").network_isolated;
    assert!(isolated, "{backend} isolates the network on this architecture");
    let out = run(d.req(&connect, d.workspace(false))).await;
    assert!(!out.stdout.contains("connected"), "{backend}: reached the network: {out:?}");
    assert_ne!(out.exit_code, Some(0), "{backend}: {out:?}");
    let out = run(d.req(&connect, SandboxPolicy::ReadOnly)).await;
    assert!(!out.stdout.contains("connected"), "{backend}: read-only reached the network: {out:?}");

    // allowed by the policy: the same command connects, still without write access elsewhere
    let out =
        run(d.req(&format!("{connect} && echo x > {}", q(&d.sibling.path().join("f.txt"))), d.workspace(true))).await;
    assert!(out.stdout.contains("connected"), "{backend}: {out:?}");
    assert!(!d.sibling.path().join("f.txt").exists(), "{backend}: {out:?}");
    // local sockets keep working without network
    let out = run(d.req(
        "bash -c 'coproc cat; echo piped >&${COPROC[1]}; read -r line <&${COPROC[0]}; echo $line'",
        d.workspace(false),
    ))
    .await;
    assert_eq!(out.stdout.trim(), "piped", "{backend}: {out:?}");
    drop(listener);
}

#[tokio::test]
async fn the_command_can_tell_which_sandbox_it_is_in() {
    let Some(backend) = backend() else { return };
    let d = Dirs::new();
    let out = run(d.req("echo \"$ODEX_SANDBOX|$TMPDIR\"", d.workspace(false))).await;
    let temp: PathBuf = std::fs::canonicalize(d.temp.path()).unwrap();
    assert_eq!(out.stdout.trim(), format!("{backend}|{}", temp.display()), "{out:?}");
    let out = run(d.req("echo \"[$ODEX_SANDBOX]\"", SandboxPolicy::FullAccess)).await;
    assert_eq!(out.stdout.trim(), "[]", "{out:?}");
    // exit codes and output pass through unchanged
    let out = run(d.req("echo out; echo err >&2; exit 7", d.workspace(false))).await;
    assert_eq!((out.exit_code, out.stdout.trim(), out.stderr.trim()), (Some(7), "out", "err"), "{out:?}");
}
