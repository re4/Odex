//! Native open/save dialogs. A save dialog is also the approval for writing a file.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use rfd::AsyncFileDialog;
use tauri::Manager;

use crate::{paths, Desktop};

fn dialog(d: &Desktop, label: &str) -> AsyncFileDialog {
    let b = AsyncFileDialog::new();
    match d.app.get_window(label) {
        Some(w) => b.set_parent(&w),
        None => b,
    }
}

fn to_strings(paths: Vec<rfd::FileHandle>) -> Vec<String> {
    paths.into_iter().map(|f| f.path().to_string_lossy().to_string()).collect()
}

/// Tests answer dialogs in advance; without an answer a test's dialog is cancelled.
fn scripted(d: &Desktop, kind: &str) -> Option<Vec<String>> {
    if !paths::e2e() {
        return None;
    }
    Some(d.e2e.take_dialog(kind).unwrap_or_default())
}

pub async fn open_folder(d: &Arc<Desktop>, label: &str, multi: bool) -> Vec<String> {
    if let Some(r) = scripted(d, "openFolder") {
        return r;
    }
    let b = dialog(d, label).set_can_create_directories(true);
    if multi {
        b.pick_folders().await.map(to_strings).unwrap_or_default()
    } else {
        b.pick_folder().await.map(|f| to_strings(vec![f])).unwrap_or_default()
    }
}

pub async fn open_files(d: &Arc<Desktop>, label: &str) -> Vec<String> {
    if let Some(r) = scripted(d, "openFiles") {
        return r;
    }
    dialog(d, label).pick_files().await.map(to_strings).unwrap_or_default()
}

fn with_default(b: AsyncFileDialog, name: &str) -> AsyncFileDialog {
    let base = Path::new(name).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| name.to_string());
    let ext = Path::new(&base).extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
    let mut b = b.set_directory(paths::downloads_dir()).set_file_name(base);
    if !ext.is_empty() {
        b = b.add_filter(ext.to_uppercase(), &[ext.as_str()]).add_filter("All files", &["*"]);
    }
    b
}

async fn pick_save(d: &Arc<Desktop>, label: &str, default_name: &str, title: Option<&str>) -> Option<PathBuf> {
    if let Some(r) = scripted(d, "save") {
        return r.into_iter().next().map(PathBuf::from);
    }
    let mut b = with_default(dialog(d, label), default_name).set_can_create_directories(true);
    if let Some(t) = title {
        b = b.set_title(t);
    }
    b.save_file().await.map(|f| f.path().to_path_buf())
}

/// Decode a `data:` URL (base64 or percent-encoded).
fn decode_data_url(url: &str) -> Option<Vec<u8>> {
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    if meta.ends_with(";base64") {
        base64::engine::general_purpose::STANDARD.decode(data.trim()).ok()
    } else {
        Some(percent_decode(data))
    }
}

fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let hex = |c: u8| (c as char).to_digit(16).map(|v| v as u8);
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(hi), Some(lo)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(hi * 16 + lo);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Save UI content (a chat image, exported text) where the user picks. Resolves to the path, or `None` if cancelled.
pub async fn save_file(
    d: &Arc<Desktop>,
    label: &str,
    default_name: &str,
    data_url: Option<&str>,
    text: Option<&str>,
) -> Result<Option<String>, String> {
    let Some(path) = pick_save(d, label, default_name, None).await else { return Ok(None) };
    let data = match data_url.and_then(decode_data_url) {
        Some(bytes) => bytes,
        None => text.unwrap_or("").as_bytes().to_vec(),
    };
    tokio::fs::write(&path, data).await.map_err(|e| e.to_string())?;
    Ok(Some(path.to_string_lossy().to_string()))
}

/// "Save as…": copy a file on disk where the user picks.
pub async fn save_copy(
    d: &Arc<Desktop>,
    label: &str,
    src: &str,
    title: Option<&str>,
) -> Result<Option<String>, String> {
    let name = Path::new(src).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let default_title = format!("Save a copy of {name}");
    let Some(dest) = pick_save(d, label, &name, Some(title.unwrap_or(&default_title))).await else { return Ok(None) };
    if paths::absolute(src) != paths::absolute(&dest.to_string_lossy()) {
        if let Some(dir) = dest.parent() {
            let _ = tokio::fs::create_dir_all(dir).await;
        }
        tokio::fs::copy(src, &dest).await.map_err(|e| e.to_string())?;
    }
    Ok(Some(dest.to_string_lossy().to_string()))
}

/// Ask where to save a download from the in-app browser. The dialog is the
/// approval: nothing downloads unless the user picks a location.
pub async fn ask_download(d: &Arc<Desktop>, label: &str, url: &str, filename: &str) -> Option<PathBuf> {
    if let Some(r) = scripted(d, "download") {
        return r.into_iter().next().map(PathBuf::from);
    }
    let host =
        url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_else(|| url.to_string());
    with_default(dialog(d, label), filename)
        .set_title(format!("Download {filename} from {host}?"))
        .save_file()
        .await
        .map(|f| f.path().to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_data_urls() {
        assert_eq!(decode_data_url("data:text/plain;base64,aGk=").unwrap(), b"hi");
        assert_eq!(decode_data_url("data:text/plain,a%20b%2").unwrap(), b"a b%2");
        assert_eq!(decode_data_url("data:,x").unwrap(), b"x");
        assert!(decode_data_url("nope").is_none());
    }
}
