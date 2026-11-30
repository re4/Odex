//! Host → UI messaging.
//!
//! Every window attaches one ordered [`Channel`] at startup. Everything the
//! host tells a window goes through it: events, engine notifications and the
//! results of the window's own calls. One ordered stream per window keeps the
//! guarantees the UI was written against (a call's result never overtakes the
//! notifications the engine sent before it).

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use serde_json::Value;
use tauri::ipc::{Channel, InvokeResponseBody};

/// A failed call: the message, plus the JSON-RPC error code for engine requests.
#[derive(Debug, Clone)]
pub struct CallError {
    pub message: String,
    pub code: Option<i64>,
}

impl CallError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), code: None }
    }
}

impl<E: std::fmt::Display> From<E> for CallError {
    fn from(e: E) -> Self {
        CallError::new(e.to_string())
    }
}

pub type CallResult = Result<Value, CallError>;

#[derive(Serialize)]
struct Event<'a, T: Serialize> {
    c: &'a str,
    p: &'a T,
}

#[derive(Serialize)]
struct Reply<'a> {
    r: u64,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    v: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    e: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<i64>,
}

/// Channels that carry what one engine says. A broadcast on them is from the local engine and
/// skips remote windows, which have an engine of their own (see [`crate::remote`]).
fn is_engine_channel(channel: &str) -> bool {
    matches!(
        channel,
        "odex:notification" | "odex:engine-state" | "odex:server-request" | "odex:server-request-resolved"
    )
}

#[derive(Default)]
pub struct Hub {
    chans: Mutex<HashMap<String, Channel>>,
}

impl Hub {
    pub fn attach(&self, label: &str, ch: Channel) {
        self.chans.lock().unwrap().insert(label.to_string(), ch);
    }

    pub fn detach(&self, label: &str) {
        self.chans.lock().unwrap().remove(label);
    }

    pub fn is_attached(&self, label: &str) -> bool {
        self.chans.lock().unwrap().contains_key(label)
    }

    /// Send one serialized batch to a window, or to every window. `local_only` leaves out
    /// remote windows: what the local engine says is not about their engine.
    fn push(&self, label: Option<&str>, json: String, local_only: bool) {
        let mut dead = Vec::new();
        {
            let chans = self.chans.lock().unwrap();
            for (l, ch) in chans.iter() {
                if label.is_some_and(|x| x != l) {
                    continue;
                }
                if local_only && label.is_none() && l.starts_with(crate::remote::LABEL_PREFIX) {
                    continue;
                }
                if ch.send(InvokeResponseBody::Json(json.clone())).is_err() {
                    dead.push(l.clone());
                }
            }
        }
        if !dead.is_empty() {
            let mut chans = self.chans.lock().unwrap();
            for l in dead {
                chans.remove(&l);
            }
        }
    }

    /// Broadcast an event to every window (engine events: to every window of the local engine).
    pub fn emit<T: Serialize>(&self, channel: &str, payload: &T) {
        if let Ok(s) = serde_json::to_string(&[Event { c: channel, p: payload }]) {
            self.push(None, s, is_engine_channel(channel));
        }
    }

    /// Send an event to one window.
    pub fn emit_to<T: Serialize>(&self, label: &str, channel: &str, payload: &T) {
        if let Ok(s) = serde_json::to_string(&[Event { c: channel, p: payload }]) {
            self.push(Some(label), s, false);
        }
    }

    /// Broadcast several events of one kind as a single message (in order).
    pub fn emit_many<T: Serialize>(&self, channel: &str, payloads: &[T]) {
        if payloads.is_empty() {
            return;
        }
        let batch: Vec<Event<'_, T>> = payloads.iter().map(|p| Event { c: channel, p }).collect();
        if let Ok(s) = serde_json::to_string(&batch) {
            self.push(None, s, is_engine_channel(channel));
        }
    }

    /// Several events of one kind for one window, as a single message (in order).
    pub fn emit_many_to<T: Serialize>(&self, label: &str, channel: &str, payloads: &[T]) {
        if payloads.is_empty() {
            return;
        }
        let batch: Vec<Event<'_, T>> = payloads.iter().map(|p| Event { c: channel, p }).collect();
        if let Ok(s) = serde_json::to_string(&batch) {
            self.push(Some(label), s, false);
        }
    }

    /// Deliver the result of call `id` to the window that made it.
    pub fn respond(&self, label: &str, id: u64, result: &CallResult) {
        let reply = match result {
            Ok(v) => Reply { r: id, ok: true, v: Some(v), e: None, code: None },
            Err(e) => Reply { r: id, ok: false, v: None, e: Some(&e.message), code: e.code },
        };
        if let Ok(s) = serde_json::to_string(&[reply]) {
            self.push(Some(label), s, false);
        }
    }
}
