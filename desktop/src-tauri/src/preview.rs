//! Live HTML previews for the Files panel.
//!
//! The UI's CSP (inherited by srcdoc/blob:/data: frames) blocks inline
//! scripts, so previews are served from a private `odex-preview` scheme
//! instead: the page gets its own (empty) CSP, runs in a sandboxed iframe
//! without same-origin, and relative assets resolve inside the HTML file's
//! folder (never outside it). Each folder gets its own unguessable host.

use std::collections::{HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use tauri::http::{Request, Response, StatusCode};

use crate::paths;

pub const SCHEME: &str = "odex-preview";
const MAX_FILE: u64 = 50 * 1024 * 1024;
const MAX_ROOTS: usize = 200;

#[derive(Default)]
struct Table {
    /// folder (case-folded on Windows) → token
    tokens: HashMap<String, String>,
    /// token → folder served under it
    roots: HashMap<String, PathBuf>,
    order: VecDeque<String>,
}

#[derive(Default)]
pub struct Preview {
    table: Mutex<Table>,
}

fn mime(path: &Path) -> &'static str {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "xhtml" => "application/xhtml+xml; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "txt" | "md" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

/// `encodeURIComponent`.
fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let hex = |c: u8| (c as char).to_digit(16).map(|v| v as u8);
    let mut i = 0;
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
    String::from_utf8_lossy(&out).into_owned()
}

impl Preview {
    fn token_for(&self, dir: &Path) -> String {
        let key = if cfg!(windows) { dir.to_string_lossy().to_lowercase() } else { dir.to_string_lossy().to_string() };
        let mut t = self.table.lock().unwrap();
        if let Some(tok) = t.tokens.get(&key) {
            return tok.clone();
        }
        let mut bytes = [0u8; 12];
        rand::fill(&mut bytes);
        let token = hex::encode(bytes);
        t.tokens.insert(key.clone(), token.clone());
        t.roots.insert(token.clone(), dir.to_path_buf());
        t.order.push_back(key);
        // keep the table small
        if t.order.len() > MAX_ROOTS {
            if let Some(old) = t.order.pop_front() {
                if let Some(old_token) = t.tokens.remove(&old) {
                    t.roots.remove(&old_token);
                }
            }
        }
        token
    }

    /// A sandboxable URL that serves `file` and its folder's assets.
    pub fn url(&self, file: &str) -> String {
        let abs = paths::absolute(file);
        let dir = abs.parent().map(Path::to_path_buf).unwrap_or_else(|| abs.clone());
        let name = abs.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let token = self.token_for(&dir);
        // WebView2 can't load custom schemes directly: wry maps http://<scheme>.<rest> onto them
        if cfg!(windows) {
            format!("http://{SCHEME}.{token}.localhost/{}", encode_component(&name))
        } else {
            format!("{SCHEME}://{token}/{}", encode_component(&name))
        }
    }

    fn resolve(&self, host: &str, path: &str) -> Result<PathBuf, StatusCode> {
        let token = host.strip_suffix(".localhost").unwrap_or(host);
        let root = self.table.lock().unwrap().roots.get(token).cloned().ok_or(StatusCode::NOT_FOUND)?;
        let rel = percent_decode(path);
        let mut file = root.clone();
        let mut named = false;
        for segment in rel.split(|c: char| c == '/' || (cfg!(windows) && c == '\\')) {
            if segment.is_empty() || segment == "." {
                continue;
            }
            // Each segment must be one plain name. `..` and absolute paths are refused, and so is
            // anything with a drive letter: joining `C:` or `C:name` onto a path *replaces* it,
            // which would serve files from outside the folder. (`:` also names NTFS streams.)
            let mut parts = Path::new(segment).components();
            let plain = matches!((parts.next(), parts.next()), (Some(Component::Normal(_)), None));
            if !plain || (cfg!(windows) && segment.contains(':')) {
                return Err(StatusCode::FORBIDDEN);
            }
            file.push(segment);
            named = true;
        }
        // belt and braces: whatever was joined, the result stays under the folder
        if !named || !file.starts_with(&root) {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(file)
    }

    /// Serve one preview request.
    pub fn handle(&self, req: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let plain = |status: StatusCode, text: &str| {
            Response::builder()
                .status(status)
                .header("content-type", "text/plain")
                .body(text.as_bytes().to_vec())
                .unwrap()
        };
        let uri = req.uri();
        let file = match self.resolve(uri.host().unwrap_or(""), uri.path()) {
            Ok(f) => f,
            Err(StatusCode::FORBIDDEN) => return plain(StatusCode::FORBIDDEN, "Forbidden"),
            Err(s) => return plain(s, "Not found"),
        };
        match std::fs::metadata(&file) {
            Ok(m) if m.is_file() && m.len() <= MAX_FILE => {}
            _ => return plain(StatusCode::NOT_FOUND, "Not found"),
        }
        match std::fs::read(&file) {
            Ok(body) => Response::builder()
                .status(StatusCode::OK)
                .header("content-type", mime(&file))
                .header("cache-control", "no-store")
                // module scripts from the opaque-origin (sandboxed) page need CORS
                .header("access-control-allow-origin", "*")
                .body(body)
                .unwrap(),
            Err(_) => plain(StatusCode::NOT_FOUND, "Not found"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_serves_outside_the_folder() {
        let p = Preview::default();
        let dir = std::env::temp_dir();
        let token = p.token_for(&dir);
        assert!(p.resolve(&token, "/index.html").is_ok());
        assert!(p.resolve(&format!("{token}.localhost"), "/a/b.css").is_ok());
        assert_eq!(p.resolve(&token, "/../secret").unwrap_err(), StatusCode::FORBIDDEN);
        assert_eq!(p.resolve(&token, "/a/%2e%2e/%2e%2e/x").unwrap_err(), StatusCode::FORBIDDEN);
        assert_eq!(p.resolve(&token, "/").unwrap_err(), StatusCode::FORBIDDEN);
        assert_eq!(p.resolve("nope", "/index.html").unwrap_err(), StatusCode::NOT_FOUND);
        if cfg!(windows) {
            assert_eq!(p.resolve(&token, "/C:/Windows/win.ini").unwrap_err(), StatusCode::FORBIDDEN);
        }
    }

    /// A drive letter after the first segment used to replace the folder (`PathBuf::push("C:x")`),
    /// so the preview served files relative to the app's working directory or another drive.
    #[test]
    fn a_drive_letter_in_a_later_segment_does_not_replace_the_folder() {
        let p = Preview::default();
        let dir = std::env::temp_dir();
        let token = p.token_for(&dir);
        let inside = p.resolve(&token, "/a/./b//c.css").unwrap();
        assert_eq!(inside, dir.join("a").join("b").join("c.css"));
        if cfg!(windows) {
            for path in [
                "/x/C:/Windows/win.ini",
                "/x/C:secret.txt",
                "/x/%43%3a/Windows/win.ini",
                "/x/D:data/secret.txt",
                "/x/..%5c..%5csecret.txt",
                "/notes.txt:stream",
            ] {
                assert_eq!(p.resolve(&token, path).unwrap_err(), StatusCode::FORBIDDEN, "{path}");
            }
        }
    }

    #[test]
    fn encodes_like_encode_uri_component() {
        assert_eq!(encode_component("a b&c.html"), "a%20b%26c.html");
        assert_eq!(percent_decode("a%20b%26c.html"), "a b&c.html");
    }
}
