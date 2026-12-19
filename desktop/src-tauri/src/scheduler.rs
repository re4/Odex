//! Opt-in handoff to a windowless worker. No login item or service is installed.
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use odex_core::{Engine, EngineOptions, EventSink};
use serde_json::Value;

use crate::{paths, secrets, settings};

fn marker() -> PathBuf {
    paths::odex_home().join("scheduler.worker")
}

fn isolated() -> bool {
    paths::e2e() || paths::user_data_override().is_some()
}

pub fn take_over() {
    if !isolated() && marker().exists() {
        if let Err(e) = std::fs::write(marker(), b"") {
            tracing::warn!("Unable to retire scheduler: {e}");
        }
    }
}

pub fn handoff() -> anyhow::Result<()> {
    if isolated() {
        return Ok(());
    }
    let mut nonce = [0u8; 16];
    rand::fill(&mut nonce);
    let ticket = hex::encode(nonce);
    std::fs::write(marker(), &ticket)?;
    let mut command = Command::new(std::env::current_exe()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
        .arg("--scheduler")
        .arg(ticket)
        .current_dir(paths::odex_home())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

struct Worker;
#[async_trait::async_trait]
impl EventSink for Worker {
    fn notify(&self, method: &str, params: Value) {
        if method != odex_protocol::notification::ASSISTANT_NOTIFY {
            return;
        }
        let title = params["title"].as_str().unwrap_or("Odex");
        let body = params["message"].as_str().unwrap_or_default();
        #[cfg(windows)]
        let _ = tauri_winrt_notification::Toast::new("dev.odex.app").title(title).text1(body).show();
        #[cfg(not(windows))]
        let _ = notify_rust::Notification::new().summary(title).body(body).appname("Odex").show();
    }

    async fn request(&self, _method: &str, _params: Value) -> anyhow::Result<Value> {
        anyhow::bail!("Interactive approvals require an open Odex window")
    }
}

pub fn run() -> anyhow::Result<()> {
    let Some(ticket) = std::env::args().nth(2).filter(|v| v.len() == 32) else { return Ok(()) };
    let current = || std::fs::read_to_string(marker()).ok().as_ref() == Some(&ticket);
    if isolated() || !current() || !settings::Settings::load().bool("keepSchedulingOnQuit") {
        return Ok(());
    }
    secrets::install_token_sealer();
    let engine = Engine::new(EngineOptions { home: odex_config::OdexHome::resolve(), profile: None })?;
    engine.set_sink(Arc::new(Worker));
    engine.set_secrets(secrets::all());
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    runtime.block_on(async {
        let shutdown = engine.start_background(false);
        let job = tokio::spawn(odex_core::background::scheduler(engine, shutdown.clone()));
        while current() && !job.is_finished() {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        shutdown.cancel();
        job.await
    })?;
    runtime.shutdown_timeout(Duration::from_secs(2));
    Ok(())
}
