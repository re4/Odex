//! Exact token counts from a model's own `tokenizer.json` (`tokenizer_path` on a model).
//!
//! Built with the `hf-tokenizer` feature, which is on by default. Without it [`load`] says so
//! and the caller stays on the calibrated ratio.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::tokens::TokenCounter;

/// The file a `tokenizer_path` names: the file itself, or `tokenizer.json` inside a model folder.
pub fn tokenizer_file(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.join("tokenizer.json")
    } else {
        path.to_path_buf()
    }
}

/// A loaded tokenizer, or why the file could not be used.
pub type Loaded = Result<Arc<dyn TokenCounter>, String>;

/// Load the tokenizer at `path` (a `tokenizer.json`, or a folder that holds one).
#[cfg(feature = "hf-tokenizer")]
pub fn load(path: &Path) -> Loaded {
    let file = tokenizer_file(path);
    let tok = tokenizers::from_file(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(Arc::new(hf::Counter::new(tok)))
}

#[cfg(not(feature = "hf-tokenizer"))]
pub fn load(path: &Path) -> Loaded {
    Err(format!(
        "{}: this build has no tokenizer support (odex-llm was built without the `hf-tokenizer` feature)",
        tokenizer_file(path).display()
    ))
}

#[cfg(feature = "hf-tokenizer")]
mod hf {
    use std::collections::HashMap;
    use std::hash::{Hash, Hasher};
    use std::sync::Mutex;

    use crate::tokens::TokenCounter;

    /// Texts shorter than this are cheap to encode again; longer ones are remembered.
    const CACHE_MIN_BYTES: usize = 256;
    /// Two bounded generations keep frequently reused prompts warm at capacity.
    const CACHE_MAX_ENTRIES: usize = 4096;

    type Key = (usize, u64);

    #[derive(Default)]
    struct Counts {
        recent: HashMap<Key, u32>,
        previous: HashMap<Key, u32>,
    }

    impl Counts {
        fn get(&mut self, key: Key) -> Option<u32> {
            if let Some(&n) = self.recent.get(&key) {
                return Some(n);
            }
            let n = self.previous.remove(&key)?;
            self.insert(key, n);
            Some(n)
        }

        fn insert(&mut self, key: Key, count: u32) {
            if self.recent.len() >= CACHE_MAX_ENTRIES / 2 {
                std::mem::swap(&mut self.recent, &mut self.previous);
                self.recent.clear();
            }
            self.recent.insert(key, count);
        }
    }

    pub(super) struct Counter {
        tok: tokenizers::Tokenizer,
        /// (length, hash) of a text → its count. A thread's history is counted again before
        /// every model call, and nearly all of it is unchanged since the last time.
        seen: Mutex<Counts>,
    }

    impl Counter {
        pub(super) fn new(tok: tokenizers::Tokenizer) -> Self {
            Self { tok, seen: Mutex::default() }
        }

        fn encode(&self, text: &str) -> u32 {
            // Count only this fragment, regardless of the model's training settings.
            let options = tokenizers::EncodeOptions::no_specials().without_truncation().without_padding();
            let mut ids = Vec::new();
            match self.tok.encode_into(text, &options, &mut ids) {
                Ok(()) => ids.len() as u32,
                // never seen in practice; err on the side of a larger prompt
                Err(_) => text.len().div_ceil(3) as u32,
            }
        }
    }

    impl TokenCounter for Counter {
        fn count(&self, text: &str) -> u32 {
            if text.len() < CACHE_MIN_BYTES {
                return self.encode(text);
            }
            let mut h = std::collections::hash_map::DefaultHasher::new();
            text.hash(&mut h);
            let key = (text.len(), h.finish());
            if let Some(n) = self.seen.lock().unwrap().get(key) {
                return n;
            }
            let n = self.encode(text);
            self.seen.lock().unwrap().insert(key, n);
            n
        }
    }

    #[test]
    fn hot_counts_survive_rotation_while_cold_counts_expire() {
        let mut seen = Counts::default();
        seen.insert((0, 0), 17);
        for i in 1..CACHE_MAX_ENTRIES * 2 {
            seen.insert((i, 0), 1);
            if i % 100 == 0 {
                assert_eq!(seen.get((0, 0)), Some(17));
            }
            assert!(seen.recent.len() + seen.previous.len() <= CACHE_MAX_ENTRIES);
        }
        assert_eq!(seen.get((1, 0)), None);
    }
}

#[cfg(all(test, feature = "hf-tokenizer"))]
mod tests {
    use super::*;

    /// A word-level tokenizer over a tiny vocabulary: every whitespace- or punctuation-separated
    /// piece is one token. Training settings must neither truncate nor pad a count.
    pub(crate) const WORD_LEVEL: &str = r#"{
      "version": "1.0",
      "truncation": { "direction": "Right", "max_length": 4, "strategy": "LongestFirst", "stride": 0 },
      "padding": { "strategy": { "Fixed": 4 }, "direction": "Right", "pad_to_multiple_of": null, "pad_id": 0, "pad_type_id": 0, "pad_token": "[UNK]" },
      "added_tokens": [
        { "id": 0, "content": "[UNK]", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true },
        { "id": 1, "content": "[BOS]", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true }
      ],
      "normalizer": null,
      "pre_tokenizer": { "type": "Whitespace" },
      "post_processor": {
        "type": "TemplateProcessing",
        "single": [ { "SpecialToken": { "id": "[BOS]", "type_id": 0 } }, { "Sequence": { "id": "A", "type_id": 0 } } ],
        "pair": [ { "Sequence": { "id": "A", "type_id": 0 } }, { "Sequence": { "id": "B", "type_id": 1 } } ],
        "special_tokens": { "[BOS]": { "id": "[BOS]", "ids": [1], "tokens": ["[BOS]"] } }
      },
      "decoder": null,
      "model": { "type": "WordLevel", "vocab": { "[UNK]": 0, "[BOS]": 1, "hello": 2, "world": 3 }, "unk_token": "[UNK]" }
    }"#;

    #[test]
    fn counts_with_the_models_tokenizer() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tokenizer.json");
        std::fs::write(&file, WORD_LEVEL).unwrap();

        let counter = load(&file).expect("the tokenizer loads");
        assert_eq!(counter.count(""), 0);
        assert_eq!(counter.count("hello world"), 2);
        // punctuation is its own piece; no [BOS] is added to a fragment of the prompt
        assert_eq!(counter.count("hello, world!"), 4);
        // the file's truncation (4 tokens) does not apply
        assert_eq!(counter.count("one two three four five six seven eight nine ten"), 10);
        // long texts go through the cache and come back the same
        let long = "hello world ".repeat(200);
        assert_eq!(counter.count(&long), 400);
        assert_eq!(counter.count(&long), 400);

        // a model folder works as well as the file inside it
        let by_folder = load(dir.path()).expect("tokenizer.json is found in the folder");
        assert_eq!(by_folder.count("hello world"), 2);
    }

    #[test]
    fn legacy_bpe_counts_use_the_merge_table() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tokenizer.json");
        std::fs::write(
            &file,
            r#"{
            "version": "1.0", "truncation": null, "padding": null, "added_tokens": [],
            "normalizer": null, "pre_tokenizer": null, "post_processor": null, "decoder": null,
            "model": { "type": "BPE", "vocab": { "a": 0, "b": 1, "ab": 2 }, "merges": ["a b"] }
        }"#,
        )
        .unwrap();
        let counter = load(&file).unwrap();
        assert_eq!(counter.count("ababba"), 4);
    }

    #[test]
    fn a_missing_or_broken_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = load(&dir.path().join("nope.json")).err().expect("no such file");
        assert!(missing.contains("nope.json"), "{missing}");
        let bad = dir.path().join("tokenizer.json");
        std::fs::write(&bad, "{ not a tokenizer").unwrap();
        let broken = load(&bad).err().expect("not a tokenizer");
        assert!(broken.contains("tokenizer.json"), "{broken}");
    }
}
