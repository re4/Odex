//! Compiles the plugins that ship with Odex (the repository's `plugins/` folder) into the engine:
//! every file of every plugin folder becomes an entry of `BUNDLED` in `bundled_plugins.rs`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with(".git") || name == "node_modules" || name == ".DS_Store" {
            continue;
        }
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.join("..").join("..").join("plugins");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut code = String::from(
        "/// One file of a bundled plugin: its path inside the plugin, and its bytes.\n\
         pub type BundledFile = (&'static str, &'static [u8]);\n\
         pub const BUNDLED: &[(&str, &[BundledFile])] = &[\n",
    );
    let mut plugins: Vec<PathBuf> = std::fs::read_dir(&root)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.join("odex-plugin.toml").is_file()).collect())
        .unwrap_or_default();
    plugins.sort();
    for plugin in plugins {
        let id = plugin.file_name().unwrap_or_default().to_string_lossy().to_string();
        let mut files = Vec::new();
        walk(&plugin, &mut files);
        files.sort();
        let _ = writeln!(code, "    ({id:?}, &[");
        for f in files {
            let rel = f.strip_prefix(&plugin).unwrap_or(&f).to_string_lossy().replace('\\', "/");
            let abs = std::fs::canonicalize(&f).unwrap_or(f);
            let abs = abs.to_string_lossy().to_string();
            // canonicalize gives a verbatim (`\\?\`) path on Windows; the plain form reads the same file
            let abs = abs.strip_prefix(r"\\?\").unwrap_or(&abs);
            let _ = writeln!(code, "        ({rel:?}, include_bytes!({abs:?})),");
        }
        code.push_str("    ]),\n");
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("bundled_plugins.rs");
    std::fs::write(out, code).expect("write bundled_plugins.rs");
}
