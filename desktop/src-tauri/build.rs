use std::path::Path;

fn main() {
    // The UI bundle (desktop/dist, built by Vite) is embedded at compile time. On a checkout
    // where it hasn't been built yet, a placeholder keeps `cargo check` / `clippy` / `test`
    // working without Node; `npm run build` (or `tauri dev`) produces the real one.
    let dist = Path::new("../dist");
    if !dist.join("index.html").exists() {
        let _ = std::fs::create_dir_all(dist);
        let _ = std::fs::write(
            dist.join("index.html"),
            "<!doctype html><meta charset=\"utf-8\"><title>Odex</title><body>The UI is not built. Run <code>npm run build</code> in desktop/.</body>\n",
        );
    }

    // Declaring the app's commands puts them under Tauri's access control: only the
    // webviews named in capabilities/ may call them (never a browser tab).
    let attributes = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(&["odex_attach", "odex_call"]));
    tauri_build::try_build(attributes).expect("failed to run the Tauri build script");
}
