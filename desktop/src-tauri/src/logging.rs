//! File logging: the engine's tracing output goes to `~/.odex/logs/engine.log`
//! (it used to be the engine process's stderr), and panics are recorded there too.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tracing_subscriber::fmt::MakeWriter;

use crate::paths;

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

/// Open a log for appending, rotating it to `<name>.old` once it grows past the cap.
pub fn open_log(name: &str) -> Option<File> {
    let dir = paths::logs_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let file: PathBuf = dir.join(name);
    if std::fs::metadata(&file).map(|m| m.len() > MAX_LOG_BYTES).unwrap_or(false) {
        let _ = std::fs::rename(&file, dir.join(format!("{name}.old")));
    }
    OpenOptions::new().create(true).append(true).open(file).ok()
}

/// Append one line to a log file (best effort).
pub fn append(name: &str, line: &str) {
    if let Some(mut f) = open_log(name) {
        let _ = writeln!(f, "{} {line}", chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    }
}

#[derive(Clone)]
struct SharedFile(Arc<Mutex<File>>);

impl Write for SharedFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).flush()
    }
}

impl<'a> MakeWriter<'a> for SharedFile {
    type Writer = SharedFile;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Install the tracing subscriber and the panic hook. Call once at startup.
pub fn init() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("ODEX_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,odex=info"));
    if let Some(mut f) = open_log("engine.log") {
        let _ = writeln!(f, "\n--- {} starting Odex {}", chrono::Utc::now().to_rfc3339(), env!("CARGO_PKG_VERSION"));
        let writer = SharedFile(Arc::new(Mutex::new(f)));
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
