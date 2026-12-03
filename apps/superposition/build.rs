//! Declares `cfg(audio_backend)` on the platforms that have a live audio backend
//! and builds the Tauri 3 + CEF application context.

use std::path::PathBuf;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(audio_backend)");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if matches!(target_os.as_str(), "macos" | "linux") {
        println!("cargo::rustc-cfg=audio_backend");
    }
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
