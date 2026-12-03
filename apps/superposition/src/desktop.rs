//! Tauri 3 + Chromium (CEF) desktop shell hosting the Superposition web UI
//! (`web/dist`) and exposing session/runtime IPC commands.

#![allow(
    clippy::needless_pass_by_value,
    reason = "Tauri #[tauri::command] extractors require State<'_, T> by value"
)]

use std::sync::Mutex;

use serde::Serialize;
use sp_session::SessionController;

use crate::ProductRuntime;

struct DesktopState {
    controller: Mutex<SessionController>,
    runtime: Mutex<Result<ProductRuntime, String>>,
    recovery_offered: bool,
}

#[derive(Serialize)]
struct RackSummaryDto {
    id: String,
    name: String,
    gain_db: f32,
    muted: bool,
    bypassed: bool,
    slot_count: usize,
}

#[derive(Serialize)]
struct SessionSummaryDto {
    dirty: bool,
    recovery_offered: bool,
    racks: Vec<RackSummaryDto>,
    catalog_count: usize,
    diagnostics: Vec<String>,
}

#[tauri::command]
fn session_summary(state: tauri::State<'_, DesktopState>) -> Result<SessionSummaryDto, String> {
    let controller = state
        .controller
        .lock()
        .map_err(|_| "session controller lock poisoned".to_owned())?;
    let runtime = state
        .runtime
        .lock()
        .map_err(|_| "runtime lock poisoned".to_owned())?;
    let racks = controller
        .document()
        .model
        .racks
        .iter()
        .map(|rack| RackSummaryDto {
            id: rack.id.0.clone(),
            name: rack.name.clone(),
            gain_db: rack.gain_db.get(),
            muted: rack.muted,
            bypassed: rack.bypassed,
            slot_count: rack.slots.len(),
        })
        .collect();
    let (catalog_count, diagnostics) = match &*runtime {
        Ok(rt) => (rt.catalog_count(), rt.diagnostics().to_vec()),
        Err(error) => (0, vec![error.clone()]),
    };
    Ok(SessionSummaryDto {
        dirty: controller.is_dirty(),
        recovery_offered: state.recovery_offered,
        racks,
        catalog_count,
        diagnostics,
    })
}

#[tauri::command]
fn save_session(state: tauri::State<'_, DesktopState>) -> Result<(), String> {
    let mut controller = state
        .controller
        .lock()
        .map_err(|_| "session controller lock poisoned".to_owned())?;
    controller
        .save()
        .map_err(|error| format!("cannot save session: {error}"))
}

#[tauri::command]
fn scan_plugins(state: tauri::State<'_, DesktopState>) -> Result<usize, String> {
    let mut runtime = state
        .runtime
        .lock()
        .map_err(|_| "runtime lock poisoned".to_owned())?;
    let rt = runtime
        .as_mut()
        .map_err(|error| format!("plug-in runtime unavailable: {error}"))?;
    rt.scan_standard_locations(false)?;
    Ok(rt.catalog_count())
}

/// Launches the Tauri 3 + Chromium (CEF) desktop window for Superposition.
pub(crate) fn run(
    controller: SessionController,
    recovery_offered: bool,
    runtime: Result<ProductRuntime, String>,
) -> Result<(), String> {
    let state = DesktopState {
        controller: Mutex::new(controller),
        runtime: Mutex::new(runtime),
        recovery_offered,
    };
    tauri::Builder::default()
        .runtime(tauri_runtime_cef::Cef::default())
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            session_summary,
            save_session,
            scan_plugins,
        ])
        .run(tauri::generate_context!())
        .map_err(|error| error.to_string())
}
