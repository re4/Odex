//! Linux integration tests with the machine's default backend: bubblewrap where it works,
//! else the Landlock fallback.
#![cfg(target_os = "linux")]

mod linux_checks;

/// Any backend will do.
const EXPECT_BACKEND: Option<&str> = None;

fn setup() {}
