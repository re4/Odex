//! Hooks for the end-to-end tests (`ODEX_E2E=1`): scripted dialog answers and
//! a record of what would have been handed to the OS. Inert otherwise.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

#[derive(Default)]
pub struct Hooks {
    dialogs: Mutex<HashMap<String, VecDeque<Vec<String>>>>,
    recorded: Mutex<Vec<(String, String)>>,
}

impl Hooks {
    /// Queue the answer for the next dialog of `kind` (`openFolder`, `openFiles`, `save`, `download`).
    pub fn set_dialog(&self, kind: &str, paths: Vec<String>) {
        self.dialogs.lock().unwrap().entry(kind.to_string()).or_default().push_back(paths);
    }

    pub fn take_dialog(&self, kind: &str) -> Option<Vec<String>> {
        self.dialogs.lock().unwrap().get_mut(kind).and_then(VecDeque::pop_front)
    }

    pub fn record(&self, kind: &str, target: &str) {
        self.recorded.lock().unwrap().push((kind.to_string(), target.to_string()));
    }

    pub fn recorded(&self, kind: &str) -> Vec<String> {
        self.recorded.lock().unwrap().iter().filter(|(k, _)| k == kind).map(|(_, t)| t.clone()).collect()
    }
}
