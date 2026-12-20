//! Local Windows dictation. Only the composer opens the microphone. The host
//! receives bounded, mono 16 kHz PCM and passes it through stdin, never a file.

#[cfg(windows)]
pub async fn transcribe(encoded: &str) -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::process::Stdio;
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;
    use tokio::process::Command;

    const LIMIT: usize = 16_000 * 2 * 60;
    if encoded.len() > LIMIT.div_ceil(3) * 4 {
        return Err("Dictate up to one minute at a time.".into());
    }
    let pcm = STANDARD.decode(encoded).map_err(|_| "Invalid audio encoding.")?;
    if pcm.is_empty() || pcm.len() > LIMIT || pcm.len() % 2 != 0 {
        return Err("No usable audio was recorded.".into());
    }

    // System.Speech uses the installed desktop recognizer and dictation
    // language. The script is fixed at build time. Audio is never executable.
    let ps = std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows folder unavailable.")?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut child = Command::new(ps)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", include_str!("dictate.ps1")])
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not start Windows speech recognition.")?;
    let output = tokio::time::timeout(Duration::from_secs(45), async move {
        let mut stdin = child.stdin.take().ok_or("Voice input unavailable.")?;
        stdin.write_all(&pcm).await.map_err(|_| "Windows could not read the recording.")?;
        drop(stdin);
        child.wait_with_output().await.map_err(|_| "Windows speech recognition stopped.")
    })
    .await
    .map_err(|_| "Transcription timed out. Try a shorter message.")??;
    match output.status.code() {
        Some(0) => {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if text.is_empty() {
                return Err("No speech recognized. Check your microphone and try again.".into());
            }
            Ok(text)
        }
        Some(2) => {
            Err("Install a Windows speech language in Settings → Time & language → Speech, then try again.".into())
        }
        _ => Err("Windows speech recognition is unavailable. Check your speech language and try again.".into()),
    }
}
