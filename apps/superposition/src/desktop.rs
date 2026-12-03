//! Tauri 3 + Chromium (CEF) desktop shell hosting the Superposition web UI
//! (`web/dist`) and exposing session/runtime IPC commands.

#![allow(
    clippy::needless_pass_by_value,
    reason = "Tauri #[tauri::command] extractors require State<'_, T> by value"
)]

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sp_model::{GainDb, Session};
use sp_session::SessionController;

use crate::ProductRuntime;

/// Builds the Tauri application context once for the crate.
///
/// Keeping `tauri::generate_context!()` at a single call site avoids duplicate
/// `_EMBED_INFO_PLIST` symbols when linking the macOS binary and test target.
pub(crate) fn tauri_context() -> tauri::Context {
    tauri::generate_context!()
}

struct DesktopState {
    controller: Mutex<SessionController>,
    runtime: Arc<Mutex<Result<ProductRuntime, String>>>,
    recovery_offered: bool,
}

#[derive(Serialize)]
struct SlotSummaryDto {
    id: String,
    name: String,
    vendor: String,
    platform: &'static str,
    bypassed: bool,
    sidechain: Option<String>,
}

#[derive(Serialize)]
struct RackSummaryDto {
    id: String,
    name: String,
    input_label: String,
    output_label: String,
    gain_db: f32,
    muted: bool,
    bypassed: bool,
    slots: Vec<SlotSummaryDto>,
}

#[derive(Deserialize)]
struct RackSaveDto {
    id: String,
    name: String,
    gain_db: f32,
    muted: bool,
    bypassed: bool,
}

#[derive(Serialize)]
struct CatalogPluginDto {
    id: String,
    name: String,
    vendor: String,
    platform: &'static str,
    sidechain_capable: bool,
}

#[derive(Serialize)]
struct SessionSummaryDto {
    dirty: bool,
    recovery_offered: bool,
    racks: Vec<RackSummaryDto>,
    catalog: Vec<CatalogPluginDto>,
    diagnostics: Vec<String>,
}

fn build_catalog_dtos(rt: &ProductRuntime) -> Vec<CatalogPluginDto> {
    rt.catalog_plugins()
        .into_iter()
        .map(|plugin| CatalogPluginDto {
            id: plugin.descriptor.identity.unique_id,
            name: plugin.descriptor.identity.name,
            vendor: plugin.descriptor.identity.vendor,
            platform: if plugin.windows {
                "Windows (Wine)"
            } else {
                "Native"
            },
            sidechain_capable: plugin.sidechain_capable,
        })
        .collect()
}

fn format_sidechain(sidechain: Option<&sp_model::SlotSidechain>) -> Option<String> {
    match sidechain? {
        sp_model::SlotSidechain::PhysicalInput(sp_model::PhysicalChannels::Mono { channel }) => {
            Some(format!("In {}", usize::from(*channel) + 1))
        }
        sp_model::SlotSidechain::PhysicalInput(sp_model::PhysicalChannels::Stereo {
            left,
            right,
        }) => Some(format!(
            "In {}-{}",
            usize::from(*left) + 1,
            usize::from(*right) + 1
        )),
        sp_model::SlotSidechain::RackOutput(rack_id) => Some(rack_id.0.clone()),
    }
}

fn apply_rack_updates(base: &Session, updates: &[RackSaveDto]) -> Result<Session, String> {
    let mut candidate = base.clone();
    for dto in updates {
        let clamped_db = if dto.gain_db.is_finite() {
            dto.gain_db.clamp(-120.0, 24.0)
        } else {
            -120.0
        };
        let gain_db = GainDb::new(clamped_db)
            .map_err(|error| format!("invalid gain for rack `{}`: {error}", dto.id))?;
        let Some(existing) = candidate.racks.iter_mut().find(|r| r.id.0 == dto.id) else {
            return Err(format!(
                "cannot save unknown rack `{}` (rack creation requires valid audio routing in the host session)",
                dto.id
            ));
        };
        existing.name.clone_from(&dto.name);
        existing.gain_db = gain_db;
        existing.muted = dto.muted;
        existing.bypassed = dto.bypassed;
    }
    candidate
        .validate()
        .map_err(|error| format!("invalid session after applying rack edits: {error}"))?;
    Ok(candidate)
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
    let (catalog, diagnostics, windows_by_class) = match &*runtime {
        Ok(rt) => {
            let dtos = build_catalog_dtos(rt);
            let platform_map: HashMap<String, &'static str> = dtos
                .iter()
                .map(|entry| (entry.id.clone(), entry.platform))
                .collect();
            (dtos, rt.diagnostics().to_vec(), platform_map)
        }
        Err(error) => (Vec::new(), vec![error.clone()], HashMap::new()),
    };
    let racks = controller
        .document()
        .model
        .racks
        .iter()
        .map(|rack| RackSummaryDto {
            id: rack.id.0.clone(),
            name: rack.name.clone(),
            input_label: rack.source_id.0.clone(),
            output_label: rack.endpoint_id.0.clone(),
            gain_db: rack.gain_db.get(),
            muted: rack.muted,
            bypassed: rack.bypassed,
            slots: rack
                .slots
                .iter()
                .map(|slot| SlotSummaryDto {
                    id: slot.id.0.clone(),
                    name: slot.plugin.identity.name.clone(),
                    vendor: slot.plugin.identity.vendor.clone(),
                    platform: windows_by_class
                        .get(&slot.plugin.identity.unique_id)
                        .copied()
                        .unwrap_or("Native"),
                    bypassed: slot.bypassed,
                    sidechain: format_sidechain(slot.sidechain.as_ref()),
                })
                .collect(),
        })
        .collect();
    Ok(SessionSummaryDto {
        dirty: controller.is_dirty(),
        recovery_offered: state.recovery_offered,
        racks,
        catalog,
        diagnostics,
    })
}

#[tauri::command]
fn save_session(
    state: tauri::State<'_, DesktopState>,
    racks: Vec<RackSaveDto>,
) -> Result<(), String> {
    let mut controller = state
        .controller
        .lock()
        .map_err(|_| "session controller lock poisoned".to_owned())?;
    let previous_model = controller.document().model.clone();
    let updated_model = apply_rack_updates(&previous_model, &racks)?;
    if updated_model != previous_model {
        controller.document_mut().model = updated_model;
    }
    if let Err(error) = controller.save() {
        controller.document_mut().model = previous_model;
        return Err(format!("cannot save session: {error}"));
    }
    Ok(())
}

#[tauri::command]
fn scan_plugins(state: tauri::State<'_, DesktopState>) -> Result<Vec<CatalogPluginDto>, String> {
    let mut runtime = state
        .runtime
        .lock()
        .map_err(|_| "runtime lock poisoned".to_owned())?;
    let rt = runtime
        .as_mut()
        .map_err(|error| format!("plug-in runtime unavailable: {error}"))?;
    rt.scan_standard_locations(false)?;
    Ok(build_catalog_dtos(rt))
}

/// Launches the Tauri 3 + Chromium (CEF) desktop window for Superposition.
pub(crate) fn run(
    controller: SessionController,
    recovery_offered: bool,
    runtime: Result<ProductRuntime, String>,
) -> Result<(), String> {
    let runtime = Arc::new(Mutex::new(runtime));
    let stop = Arc::new(AtomicBool::new(false));
    let poller_runtime = Arc::clone(&runtime);
    let poller_stop = Arc::clone(&stop);
    let poller = std::thread::Builder::new()
        .name("sp-runtime-poll".to_owned())
        .spawn(move || {
            while !poller_stop.load(Ordering::Relaxed) {
                if let Ok(mut guard) = poller_runtime.lock()
                    && let Ok(product) = guard.as_mut()
                {
                    product.poll();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        })
        .map_err(|error| format!("cannot start runtime poll thread: {error}"))?;

    let state = DesktopState {
        controller: Mutex::new(controller),
        runtime,
        recovery_offered,
    };
    let result = tauri::Builder::default()
        .runtime(tauri_runtime_cef::Cef::default())
        .manage(state)
        .setup(|app| {
            tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("Superposition")
            .inner_size(1280.0, 800.0)
            .min_inner_size(960.0, 640.0)
            .resizable(true)
            .build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            session_summary,
            save_session,
            scan_plugins,
        ])
        .run(tauri_context())
        .map_err(|error| error.to_string());

    stop.store(true, Ordering::Relaxed);
    let _ = poller.join();
    result
}

#[cfg(test)]
mod tests {
    use super::{RackSaveDto, apply_rack_updates};

    #[test]
    fn apply_rack_updates_rejects_unknown_rack_without_fabricating_routes() {
        let session = sp_model::Session::new();
        let err = apply_rack_updates(
            &session,
            &[RackSaveDto {
                id: "rack-99".to_owned(),
                name: "Demo".to_owned(),
                gain_db: 0.0,
                muted: false,
                bypassed: false,
            }],
        )
        .expect_err("unknown rack id must fail validation");
        assert!(err.contains("unknown rack `rack-99`"));
    }
}
