//! Read-only project files for SSH windows and portable, text-only thread history.
use crate::api::start_thread_inner;
use crate::engine::{EResult, Engine, EngineError};
use crate::rollout::RolloutLine;
use crate::thread::{new_id, now_ms};
use odex_context::{EntryKind, HistoryEntry};
use odex_llm::types::ChatMessage;
use odex_protocol::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn bad(msg: impl ToString) -> EngineError {
    EngineError::new(jsonrpc::error_codes::INVALID_PARAMS, msg.to_string())
}

pub async fn thread_handoff(engine: &Engine, p: ThreadTransferParams) -> EResult<ThreadResponse> {
    if p.messages.is_empty()
        || p.messages.len() > 4096
        || p.messages.iter().map(|m| m.text.len()).sum::<usize>() > 2_000_000
    {
        return Err(bad("Provide a transcript with 1–4096 messages and at most 2 MB of text."));
    }
    if p.messages.iter().any(|m| m.text.trim().is_empty()) {
        return Err(bad("Empty transcript message"));
    }
    let rt = start_thread_inner(
        engine,
        ThreadStartParams {
            name: Some(p.name.chars().take(160).collect()),
            project_id: p.project_id,
            ..Default::default()
        },
    )
    .await?;
    // No tool calls, permissions, paths or model settings are imported from another host.
    let id = new_id("turn");
    let mut turn = Turn {
        id: id.clone(),
        thread_id: rt.id.clone(),
        status: TurnStatus::Completed,
        mode: TurnMode::Default,
        started_at: now_ms(),
        completed_at: Some(now_ms()),
        error: None,
        usage: TokenUsage::default(),
        items: vec![],
    };
    rt.log(RolloutLine::TurnStarted { turn: turn.clone() });
    let mut ctx = rt.ctx.lock().await;
    let est = Default::default();
    let preview = p.messages.first().unwrap().text.chars().take(120).collect::<String>();
    for message in p.messages {
        let text = message.text;
        let (kind, chat, item) = if message.user {
            (
                EntryKind::User,
                ChatMessage::user(text.clone()),
                ThreadItem::UserMessage { id: new_id("item"), content: vec![UserInput::Text { text }], steer: false },
            )
        } else {
            (
                EntryKind::Assistant,
                ChatMessage::assistant(text.clone()),
                ThreadItem::AgentMessage { id: new_id("item"), text },
            )
        };
        ctx.push(HistoryEntry::new(&id, 1, kind, chat), &est, 0);
        rt.log(RolloutLine::Item { turn_id: id.clone(), item: item.clone() });
        turn.items.push(item);
    }
    rt.log(RolloutLine::Checkpoint { state: ctx.clone() });
    drop(ctx);
    rt.log(RolloutLine::TurnCompleted { turn: Turn { items: vec![], ..turn.clone() } });
    rt.turns.lock().unwrap().push(turn);
    rt.turn_counter.store(1, std::sync::atomic::Ordering::SeqCst);
    engine.update_thread(&rt, |t| t.preview = preview);
    Ok(ThreadResponse { thread: rt.thread() })
}

fn mtime(m: &std::fs::Metadata) -> f64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0., |d| d.as_secs_f64() * 1000.)
}

fn read_workspace(roots: Vec<PathBuf>, p: WorkspaceFileParams) -> EResult<Value> {
    use std::io::Read;
    let path = Path::new(&p.path);
    let real = match path.canonicalize() {
        Ok(r) => r,
        Err(_) if p.operation == "stat" => {
            return Ok(json!({"exists":false,"isDir":false,"size":0,"mtime":0,"real":p.path}))
        }
        Err(e) => return Err(bad(e)),
    };
    if !roots.iter().any(|r| r.canonicalize().is_ok_and(|root| real.starts_with(root))) {
        return Err(bad("Select a folder in a trusted remote project."));
    }
    let meta = real.metadata().map_err(bad)?;
    match p.operation.as_str() {
        "stat" => Ok(json!({"exists":true,"isDir":meta.is_dir(),"size":meta.len(),"real":real,"mtime":mtime(&meta)})),
        "list" => {
            let mut entries = Vec::new();
            for ent in std::fs::read_dir(&real).map_err(bad)?.flatten().take(20001) {
                if entries.len() >= 20000 {
                    return Err(bad("Remote folder has more than 20,000 entries."));
                }
                let Ok(m) = ent.metadata() else { continue };
                entries.push(json!({"name":ent.file_name().to_string_lossy(),"path":path.join(ent.file_name()),"isDir":m.is_dir(),"isSymlink":m.is_symlink(),"size":m.len(),"mtime":mtime(&m)}));
            }
            Ok(Value::Array(entries))
        }
        "read" if meta.is_file() => {
            let size = meta.len();
            let limit = u64::from(p.max_bytes.unwrap_or(2_000_000)).min(8_000_000);
            if size > limit {
                return Ok(json!({"kind":"tooLarge","size":size}));
            }
            let mut bytes = Vec::new();
            std::fs::File::open(real).map_err(bad)?.take(limit + 1).read_to_end(&mut bytes).map_err(bad)?;
            if bytes.len() as u64 > limit {
                return Ok(json!({"kind":"tooLarge","size":size}));
            }
            let mime = match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
                "png" => Some("image/png"),
                "jpg" | "jpeg" => Some("image/jpeg"),
                "gif" => Some("image/gif"),
                "webp" => Some("image/webp"),
                _ => None,
            };
            if let Some(mime) = mime {
                use base64::Engine as _;
                let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
                return Ok(
                    json!({"kind":"media","mime":mime,"size":size,"dataUrl":format!("data:{mime};base64,{encoded}")}),
                );
            }
            match String::from_utf8(bytes) {
                Ok(text) if !text.contains('\0') => {
                    Ok(json!({"kind":"text","text":text,"size":size,"mtime":mtime(&meta)}))
                }
                _ => Ok(json!({"kind":"binary","size":size})),
            }
        }
        _ => Err(bad("Expected a remote file read, directory listing or stat")),
    }
}

pub async fn workspace_file(engine: &Engine, p: WorkspaceFileParams) -> EResult<WorkspaceFileResponse> {
    let roots = engine
        .store
        .projects()
        .map_err(EngineError::from)?
        .into_iter()
        .flat_map(|pr| pr.folders)
        .map(PathBuf::from)
        .filter(|root| engine.is_trusted(root))
        .collect();
    let value = tokio::task::spawn_blocking(move || read_workspace(roots, p)).await.map_err(bad)??;
    Ok(WorkspaceFileResponse { value })
}
