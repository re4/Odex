//! The same checks with bubblewrap switched off, so the Landlock + seccomp fallback is what
//! runs, also on machines (and CI) where bubblewrap works. Skipped on kernels without
//! Landlock ABI 3.
#![cfg(target_os = "linux")]

mod linux_checks;

const EXPECT_BACKEND: Option<&str> = Some("landlock");

fn setup() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // before the first sandbox call: the backend is chosen once per process
    ONCE.call_once(|| std::env::set_var("ODEX_SANDBOX_NO_BWRAP", "1"));
}
