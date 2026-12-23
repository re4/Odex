//! NeMo runs in a private subprocess so driver failures cannot crash the UI.
//! Partial captions append PCM to one recognizer stream. A final request always
//! carries a complete copy so it can survive a lost stream or a GPU failure.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio::time::{sleep_until, timeout, Instant};

const MODEL: &str = "nemotron-3.5-asr-streaming-0.6b.q8_0.gguf";
const SECOND: usize = 16_000 * 2; // signed 16-bit little-endian mono PCM
const LIMIT: usize = SECOND * 60;
const IDLE: Duration = Duration::from_secs(30);
const GPU: &str = "vulkan";
const CPU: &str = "cpu";

type Slot = Mutex<Option<Worker>>;
static GRAPHICS: Slot = Mutex::const_new(None);
static PROCESSOR: Slot = Mutex::const_new(None);
static GPU_FAILED: AtomicBool = AtomicBool::new(false);

// Same operation order as speech-worker.cpp.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Begin,
    Append,
    Finish,
    Whole,
}

struct Worker {
    child: Child,
    stream: Option<(String, usize)>,
    expires: Instant,
}

pub struct Request<'a> {
    pub window: &'a str,
    pub id: &'a str,
    pub language: &'a str,
    pub preview: bool,
    pub live: bool,
    pub offset: usize,
    pub gpu: bool,
}

fn decode(encoded: &str, offset: usize) -> Result<Vec<u8>, String> {
    if encoded.len() > LIMIT.div_ceil(3) * 4 {
        return Err("Dictate up to one minute at a time.".into());
    }
    let pcm = STANDARD.decode(encoded).map_err(|_| "Invalid audio encoding.")?;
    if pcm.is_empty()
        || !pcm.len().is_multiple_of(2)
        || !offset.is_multiple_of(2)
        || offset.saturating_add(pcm.len()) > LIMIT
    {
        return Err("No usable audio was recorded.".into());
    }
    Ok(pcm)
}

/// Extra silence changes the features of very short recordings. Keep two 80 ms
/// encoder frames on each side to preserve soft consonants. Never shift a long
/// recording relative to the samples already processed by the streaming model.
fn short_clip(pcm: &[u8]) -> &[u8] {
    const PAD: usize = SECOND * 160 / 1000;
    let (samples, _) = pcm.as_chunks::<2>();
    let audible = |pair: &[u8; 2]| i16::from_le_bytes(*pair).unsigned_abs() > 185;
    let Some(first) = samples.iter().position(audible) else { return pcm };
    let last = samples.iter().rposition(audible).unwrap();
    let from = (first * 2).saturating_sub(PAD);
    let to = ((last + 1) * 2 + PAD).min(pcm.len());
    if to - from <= 2 * SECOND {
        &pcm[from..to]
    } else {
        pcm
    }
}

fn locale(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() == 5
        && bytes[2] == b'-'
        && bytes[..2].iter().all(u8::is_ascii_lowercase)
        && bytes[3..].iter().all(u8::is_ascii_uppercase)
    {
        value
    } else {
        "auto"
    }
}

// In a direct address, the unstressed first vowel of "Odex" can be decoded
// as "adex". Only apply the app spelling to the salutation in live Odive.
// Preserve personal names, quotes in dictation, and stand-alone commands.
fn spelling(text: String, live: bool, language: &str) -> String {
    if !live || !(language == "auto" || language.starts_with("en-")) {
        return text;
    }
    static ADDRESS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^((?:hello|hi|hey)[, ]+)(?:adex|o[ -]?dex|o decks)\b").unwrap()
    });
    ADDRESS.replace(&text, "${1}Odex").into_owned()
}

fn use_gpu(enabled: bool) -> bool {
    enabled
        && !GPU_FAILED.load(Ordering::Relaxed)
        && std::env::var_os("SystemRoot").is_some_and(|root| Path::new(&root).join("System32/vulkan-1.dll").is_file())
}

fn start(dir: &Path, device: &str) -> io::Result<Worker> {
    let child = Command::new(dir.join(device).join("odex-speech.exe"))
        .current_dir(dir)
        .env_remove("GGML_BACKEND_PATH")
        .args([device, MODEL])
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(Worker { child, stream: None, expires: Instant::now() + IDLE })
}

async fn expire(slot: &'static Slot) {
    loop {
        let deadline = {
            let mut locked = slot.lock().await;
            let Some(worker) = locked.as_ref() else { return };
            if worker.expires <= Instant::now() {
                *locked = None;
                return;
            }
            worker.expires
        };
        sleep_until(deadline).await;
    }
}

fn slot(device: &str) -> &'static Slot {
    if device == GPU {
        &GRAPHICS
    } else {
        &PROCESSOR
    }
}

pub async fn warm(dir: &Path, gpu: bool) {
    let device = if use_gpu(gpu) { GPU } else { CPU };
    let mut locked = slot(device).lock().await;
    if let Some(worker) = locked.as_mut() {
        worker.expires = Instant::now() + IDLE;
    } else if let Ok(worker) = start(dir, device) {
        *locked = Some(worker);
        tokio::spawn(expire(slot(device)));
    }
}

impl Worker {
    async fn exchange(&mut self, op: Op, language: &str, pcm: &[u8]) -> io::Result<String> {
        let stdin = self.child.stdin.as_mut().unwrap();
        stdin.write_all(&[op as u8, language.len() as u8]).await?;
        stdin.write_u32_le((pcm.len() / 2) as u32).await?;
        stdin.write_all(language.as_bytes()).await?;
        stdin.write_all(pcm).await?;
        stdin.flush().await?;
        let stdout = self.child.stdout.as_mut().unwrap();
        let len = stdout.read_u32_le().await? as usize;
        if len > 64 * 1024 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = vec![0; len];
        stdout.read_exact(&mut bytes).await?;
        String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData.into())
    }
}

impl Request<'_> {
    fn operation(&self, previous: Option<usize>, length: usize) -> Option<(Op, usize)> {
        if self.preview {
            return if self.offset == 0 {
                Some((Op::Begin, 0))
            } else if previous == Some(self.offset) {
                Some((Op::Append, 0))
            } else {
                None // request a fresh snapshot if another window took the stream
            };
        }
        if let Some(n) = previous.filter(|&n| n <= length && length > 2 * SECOND) {
            Some((Op::Finish, n))
        } else {
            Some((Op::Whole, 0))
        }
    }

    async fn run(&self, dir: &Path, device: &str, pcm: &[u8]) -> io::Result<Value> {
        let language = locale(self.language);
        let key = format!("{}:{}:{}", self.window, self.id, language);
        let mut locked = slot(device).lock().await;
        let previous = locked.as_ref().and_then(|w| w.stream.as_ref()).filter(|(id, _)| id == &key).map(|(_, n)| *n);
        let Some((op, skip)) = self.operation(previous, pcm.len()) else {
            return Ok(json!({"text":"", "reset":true}));
        };
        // Take ownership during I/O. A cancelled call must not leave a half-read
        // response in the pipe for the next microphone session.
        let mut worker = match locked.take() {
            Some(worker) => worker,
            None => {
                let worker = start(dir, device)?;
                tokio::spawn(expire(slot(device)));
                worker
            }
        };
        let limit = Duration::from_secs(if self.preview { 10 } else { 75 });
        let output = timeout(limit, worker.exchange(op, language, &pcm[skip..])).await??;
        if self.preview {
            worker.stream = Some((key, self.offset + pcm.len()));
        } else if previous.is_some() {
            worker.stream = None;
        }
        worker.expires = Instant::now() + IDLE;
        *locked = Some(worker);
        let text = spelling(output.split_whitespace().collect::<Vec<_>>().join(" "), self.live, language);
        if self.preview {
            Ok(json!({"text":text, "device":device}))
        } else {
            Ok(Value::String(text))
        }
    }

    pub async fn transcribe(&self, dir: &Path, encoded: &str) -> Result<Value, String> {
        if self.id.len() > 64 || (!self.preview && self.offset != 0) {
            return Err("Invalid voice input.".into());
        }
        let pcm = decode(encoded, self.offset)?;
        let pcm = if self.preview { pcm.as_slice() } else { short_clip(&pcm) };
        if !dir.join(MODEL).is_file() {
            return Err("The speech model is missing. Reinstall Odex to restore offline dictation.".into());
        }
        // The Vulkan RNNT backend always uses a streaming graph. The CPU's
        // whole-utterance graph recovers short words that streaming can omit.
        let prefer_gpu = self.preview || pcm.len() > 2 * SECOND;
        let result = if prefer_gpu && use_gpu(self.gpu) {
            match self.run(dir, GPU, pcm).await {
                // A short word can be surrounded by a long pause in manual
                // dictation. Give that recording the same independent check.
                Ok(value) if !self.preview && !self.live && value.as_str() == Some("") => self.run(dir, CPU, pcm).await,
                Ok(value) => Ok(value),
                Err(_) => {
                    GPU_FAILED.store(true, Ordering::Relaxed);
                    self.run(dir, CPU, pcm).await
                }
            }
        } else {
            self.run(dir, CPU, pcm).await
        }
        .map_err(|_| "Nemotron could not transcribe the recording. Try again or repair the installation.")?;
        if !self.preview && !self.live && result.as_str() == Some("") {
            return Err("No speech detected. Check your microphone and try again.".into());
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_clips_preserve_soft_edges_and_long_clips_keep_stream_offsets() {
        let mut audio = vec![0; 3 * SECOND];
        audio[SECOND..SECOND + 2].copy_from_slice(&i16::MIN.to_le_bytes());
        audio[SECOND + 3200..SECOND + 3202].copy_from_slice(&500i16.to_le_bytes());
        assert_eq!(short_clip(&audio), &audio[SECOND - 5120..SECOND + 3202 + 5120]);
        audio[2 * SECOND + 24000..2 * SECOND + 24002].copy_from_slice(&500i16.to_le_bytes());
        assert_eq!(short_clip(&audio), audio);
        assert_eq!(short_clip(&[0, 0]), &[0, 0]);
        assert_eq!(short_clip(&[0, 128]), &[0, 128]);
    }

    #[test]
    fn only_normalizes_direct_addresses_in_odive() {
        assert_eq!(spelling("Hello adex.".into(), true, "auto"), "Hello Odex.");
        assert_eq!(spelling("Hey, O Dex".into(), true, "en-GB"), "Hey, Odex");
        for text in ["Hello Rex.", "Hello Alex.", "Hi!", "Bye!", "Write hello adex.", "Hi adextra"] {
            assert_eq!(spelling(text.into(), true, "auto"), text);
        }
        assert_eq!(spelling("Hello adex.".into(), false, "auto"), "Hello adex.");
        assert_eq!(spelling("Hello adex.".into(), true, "de-DE"), "Hello adex.");
    }

    #[test]
    fn checks_complete_audio_and_incremental_limits() {
        for input in ["", "invalid!", "AA=="] {
            assert!(decode(input, 0).is_err());
        }
        let input = STANDARD.encode([0, 128, 255, 127]);
        assert_eq!(decode(&input, LIMIT - 4).unwrap(), [0, 128, 255, 127]);
        assert!(decode(&input, LIMIT - 2).is_err());
        assert!(decode(&input, usize::MAX).is_err());
        assert!(decode(&STANDARD.encode(vec![0; LIMIT + 2]), 0).is_err());
    }

    #[test]
    fn language_hints_are_whole_locales_or_auto() {
        for id in ["fr-CA", "pt-BR", "zh-CN", "en-US"] {
            assert_eq!(locale(id), id);
        }
        for id in ["", "auto", "en", "en-US\0", "english", "pt-pt"] {
            assert_eq!(locale(id), "auto");
        }
    }

    #[test]
    fn interrupted_streams_restart_and_final_audio_is_never_duplicated() {
        let mut req =
            Request { window: "odive", id: "1", language: "auto", preview: true, live: true, offset: 0, gpu: true };
        assert_eq!(req.operation(None, SECOND), Some((Op::Begin, 0)));
        req.offset = SECOND;
        assert_eq!(req.operation(Some(SECOND), SECOND), Some((Op::Append, 0)));
        assert_eq!(req.operation(None, SECOND), None);
        assert_eq!(req.operation(Some(2 * SECOND), SECOND), None);
        req.preview = false;
        req.offset = 0;
        assert_eq!(req.operation(Some(SECOND), SECOND), Some((Op::Whole, 0)));
        assert_eq!(req.operation(Some(SECOND), 3 * SECOND), Some((Op::Finish, SECOND)));
        assert_eq!(req.operation(None, 3 * SECOND), Some((Op::Whole, 0)));
    }
}
