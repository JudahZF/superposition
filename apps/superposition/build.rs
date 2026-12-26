//! Builds the Tauri 3 + CEF application context.

use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"),
    );
    let dist_dir = manifest_dir.join("../../web/dist");
    if !dist_dir.exists() {
        let _ = std::fs::create_dir_all(&dist_dir);
        let _ = std::fs::write(
            dist_dir.join("index.html"),
            "<!doctype html><html><body>Build web/ first (`pnpm --dir web build`).</body></html>\n",
        );
    }
    tauri_build::build();
}
