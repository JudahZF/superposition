//! Tauri 3 + Chromium (CEF) desktop shell hosting the Superposition web UI
//! (`web/dist`) and exposing session/runtime IPC commands.

#![allow(
    clippy::needless_pass_by_value,
    reason = "Tauri #[tauri::command] extractors require State<'_, T> by value"
)]

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sp_model::{EndpointId, GainDb, Rack, RackId, RackTopology, SourceId};
use sp_session::SessionController;

use crate::ProductRuntime;

struct DesktopState {
    controller: Mutex<SessionController>,
    runtime: Arc<Mutex<Result<ProductRuntime, String>>>,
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
    let (catalog, diagnostics) = match &*runtime {
        Ok(rt) => (build_catalog_dtos(rt), rt.diagnostics().to_vec()),
        Err(error) => (Vec::new(), vec![error.clone()]),
    };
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
    {
        let model = &mut controller.document_mut().model;
        for dto in racks {
            let clamped_db = if dto.gain_db.is_finite() {
                dto.gain_db.clamp(-120.0, 24.0)
            } else {
                -120.0
            };
            let gain_db = GainDb::new(clamped_db)
                .map_err(|error| format!("invalid gain for rack `{}`: {error}", dto.id))?;
            if let Some(existing) = model.racks.iter_mut().find(|r| r.id.0 == dto.id) {
                existing.name = dto.name;
                existing.gain_db = gain_db;
                existing.muted = dto.muted;
                existing.bypassed = dto.bypassed;
            } else {
                model.racks.push(Rack {
                    id: RackId(dto.id),
                    name: dto.name,
                    source_id: SourceId("in-1-2".to_owned()),
                    endpoint_id: EndpointId("out-1-2".to_owned()),
                    topology: RackTopology::default(),
                    gain_db,
                    muted: dto.muted,
                    bypassed: dto.bypassed,
                    slots: Vec::new(),
                });
            }
        }
    }
    controller
        .save()
        .map_err(|error| format!("cannot save session: {error}"))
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
        .invoke_handler(tauri::generate_handler![
            session_summary,
            save_session,
            scan_plugins,
        ])
        .run(tauri::generate_context!())
        .map_err(|error| error.to_string());

    stop.store(true, Ordering::Relaxed);
    let _ = poller.join();
    result
}
