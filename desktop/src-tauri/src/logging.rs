//! File logging: the engine's tracing output goes to `~/.odex/logs/engine.log`
//! (it used to be the engine process's stderr), and panics are recorded there too.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tracing_subscriber::fmt::MakeWriter;

use crate::paths;

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

/// Open `dir/name` for appending, rotating it to `<name>.old` once it has grown past `cap`.
fn open_in(dir: &Path, name: &str, cap: u64) -> Option<File> {
    std::fs::create_dir_all(dir).ok()?;
    let file: PathBuf = dir.join(name);
    if std::fs::metadata(&file).map(|m| m.len() > cap).unwrap_or(false) {
        let _ = std::fs::rename(&file, dir.join(format!("{name}.old")));
    }
    OpenOptions::new().create(true).append(true).open(file).ok()
}

/// Open a log for appending, rotating it to `<name>.old` once it grows past the cap.
pub fn open_log(name: &str) -> Option<File> {
    open_in(&paths::logs_dir(), name, MAX_LOG_BYTES)
}

/// Append one line to a log file (best effort).
pub fn append(name: &str, line: &str) {
    if let Some(mut f) = open_log(name) {
        let _ = writeln!(f, "{} {line}", chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    }
}

/// A log that is kept open and rotates while it is written to. Checking the size only when the
/// app starts let a long session grow the file without bound.
struct RotatingLog {
    dir: PathBuf,
    name: String,
    cap: u64,
    file: File,
    /// Size of the open file, as far as this writer knows.
    written: u64,
}

impl RotatingLog {
    fn open(dir: &Path, name: &str, cap: u64) -> Option<Self> {
        let file = open_in(dir, name, cap)?;
        let written = file.metadata().map(|m| m.len()).unwrap_or(0);
        Some(Self { dir: dir.to_path_buf(), name: name.to_string(), cap, file, written })
    }

    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.written > self.cap {
            // `open_in` moves the full file aside and starts a new one; if that fails, keep
            // writing where we are and try again after another `cap` bytes
            if let Some(fresh) = open_in(&self.dir, &self.name, self.cap) {
                self.written = fresh.metadata().map(|m| m.len()).unwrap_or(0);
                self.file = fresh;
            } else {
                self.written = 0;
            }
        }
        let n = self.file.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }
}

#[derive(Clone)]
struct SharedLog(Arc<Mutex<RotatingLog>>);

impl Write for SharedLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).file.flush()
    }
}

impl<'a> MakeWriter<'a> for SharedLog {
    type Writer = SharedLog;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Install the tracing subscriber and the panic hook. Call once at startup.
pub fn init() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("ODEX_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,odex=info"));
    if let Some(mut log) = RotatingLog::open(&paths::logs_dir(), "engine.log", MAX_LOG_BYTES) {
        let banner = format!("\n--- {} starting Odex {}\n", chrono::Utc::now().to_rfc3339(), env!("CARGO_PKG_VERSION"));
        let _ = log.write(banner.as_bytes());
        let writer = SharedLog(Arc::new(Mutex::new(log)));
        let _ = tracing_subscriber::fmt().with_env_filter(filter).with_writer(writer).with_ansi(false).try_init();
    } else {
        let _ =
            tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).with_ansi(false).try_init();
    }

    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("?").to_string();
        append("engine.log", &format!("PANIC on thread `{name}`: {info}"));
        // remembered so a request that died with the panic can say what happened
        if name.starts_with(crate::engine::THREAD_PREFIX) {
            crate::engine::note_panic(info.to_string());
        }
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_while_running_and_keeps_one_old_file() {
        let dir = std::env::temp_dir().join(format!("odex-log-rotation-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut log = RotatingLog::open(&dir, "engine.log", 100).unwrap();
        let line = |n: usize| format!("{n:02} {}\n", "x".repeat(56));
        for n in 0..5 {
            log.write(line(n).as_bytes()).unwrap();
        }
        // 60-byte lines against a 100-byte cap: the file is moved aside every other line
        let current = std::fs::read_to_string(dir.join("engine.log")).unwrap();
        let old = std::fs::read_to_string(dir.join("engine.log.old")).unwrap();
        assert_eq!(current, line(4));
        assert_eq!(old, format!("{}{}", line(2), line(3)));
        assert!(current.len() as u64 <= 100 + 60 && old.len() as u64 <= 100 + 60, "neither file outgrows the cap");
        // a new session appends to the same file
        drop(log);
        let mut log = RotatingLog::open(&dir, "engine.log", 100).unwrap();
        log.write(b"next session\n").unwrap();
        assert!(std::fs::read_to_string(dir.join("engine.log")).unwrap().ends_with("next session\n"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
