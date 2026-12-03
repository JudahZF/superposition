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
use sp_model::{
    ChannelLayout, Endpoint, EndpointId, GainDb, PhysicalChannels, PluginInstanceId, PluginSlot,
    Rack, RackChannelRoute, RackId, RackTopology, Session, Source, SourceId,
};
use sp_session::SessionController;

use crate::{CatalogPlugin, ProductRuntime};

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
    plugin_unique_id: String,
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
struct SlotSaveDto {
    id: String,
    plugin_unique_id: String,
    bypassed: bool,
}

#[derive(Deserialize)]
struct RackSaveDto {
    id: String,
    name: String,
    gain_db: f32,
    muted: bool,
    bypassed: bool,
    #[serde(default)]
    slots: Vec<SlotSaveDto>,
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

fn format_channels(prefix: &str, channels: PhysicalChannels) -> String {
    match channels {
        PhysicalChannels::Mono { channel } => format!("{prefix} {}", usize::from(channel) + 1),
        PhysicalChannels::Stereo { left, right } => format!(
            "{prefix} {}–{}",
            usize::from(left) + 1,
            usize::from(right) + 1
        ),
    }
}

fn format_sidechain(sidechain: Option<&sp_model::SlotSidechain>) -> Option<String> {
    match sidechain? {
        sp_model::SlotSidechain::PhysicalInput(ch) => Some(format_channels("In", *ch)),
        sp_model::SlotSidechain::RackOutput(rack_id) => Some(rack_id.0.clone()),
    }
}

fn format_rack_route_labels(model: &Session, rack: &Rack) -> (String, String) {
    if let Some(route) = model.rack_routes.get(&rack.id) {
        let input = route
            .input
            .map_or_else(|| "Instrument".to_owned(), |ch| format_channels("In", ch));
        let output = format_channels("Out", route.output);
        return (input, output);
    }
    let input = model
        .sources
        .iter()
        .find(|src| src.id == rack.source_id)
        .map_or_else(|| rack.source_id.0.clone(), |src| src.name.clone());
    let output = model
        .endpoints
        .iter()
        .find(|ep| ep.id == rack.endpoint_id)
        .map_or_else(|| rack.endpoint_id.0.clone(), |ep| ep.name.clone());
    (input, output)
}

fn next_unused_stereo_pair(used: &[bool; 64]) -> Result<PhysicalChannels, String> {
    for left in (0_u8..63_u8).step_by(2) {
        let right = left + 1;
        if !used[usize::from(left)] && !used[usize::from(right)] {
            return Ok(PhysicalChannels::Stereo { left, right });
        }
    }
    Err("no free stereo audio channel pair available (all 64 channels in use)".to_owned())
}

fn mark_channels(used: &mut [bool; 64], channels: PhysicalChannels) {
    match channels {
        PhysicalChannels::Mono { channel } => {
            if let Some(slot) = used.get_mut(usize::from(channel)) {
                *slot = true;
            }
        }
        PhysicalChannels::Stereo { left, right } => {
            if let Some(slot) = used.get_mut(usize::from(left)) {
                *slot = true;
            }
            if let Some(slot) = used.get_mut(usize::from(right)) {
                *slot = true;
            }
        }
    }
}

fn allocate_next_rack_route(model: &Session) -> Result<RackChannelRoute, String> {
    let mut used_in = [false; 64];
    let mut used_out = [false; 64];
    for rack in &model.racks {
        if let Some(route) = model.rack_routes.get(&rack.id) {
            if let Some(input) = route.input {
                mark_channels(&mut used_in, input);
            }
            mark_channels(&mut used_out, route.output);
        } else {
            // Racks without an explicit route default to the first stereo pair (0, 1).
            let default_pair = PhysicalChannels::Stereo { left: 0, right: 1 };
            mark_channels(&mut used_in, default_pair);
            mark_channels(&mut used_out, default_pair);
        }
    }
    Ok(RackChannelRoute {
        input: Some(next_unused_stereo_pair(&used_in)?),
        output: next_unused_stereo_pair(&used_out)?,
    })
}

fn ensure_default_source_and_endpoint(model: &mut Session) -> (SourceId, EndpointId) {
    let source_id = if let Some(first) = model.sources.first() {
        first.id.clone()
    } else {
        let id = SourceId("src-default".to_owned());
        model.sources.push(Source {
            id: id.clone(),
            name: "In 1–2".to_owned(),
            layout: ChannelLayout::Stereo,
        });
        id
    };
    let endpoint_id = if let Some(first) = model.endpoints.first() {
        first.id.clone()
    } else {
        let id = EndpointId("ep-default".to_owned());
        model.endpoints.push(Endpoint {
            id: id.clone(),
            name: "Out 1–2".to_owned(),
            layout: ChannelLayout::Stereo,
        });
        id
    };
    (source_id, endpoint_id)
}

fn build_updated_slots(
    existing_slots: &[PluginSlot],
    slot_dtos: &[SlotSaveDto],
    catalog: &[CatalogPlugin],
) -> Result<Vec<PluginSlot>, String> {
    let mut updated = Vec::with_capacity(slot_dtos.len());
    for slot_dto in slot_dtos {
        if let Some(existing) = existing_slots.iter().find(|s| s.id.0 == slot_dto.id) {
            let mut next = existing.clone();
            next.bypassed = slot_dto.bypassed;
            updated.push(next);
        } else if let Some(cat) = catalog
            .iter()
            .find(|c| c.descriptor.identity.unique_id == slot_dto.plugin_unique_id)
        {
            updated.push(PluginSlot {
                id: PluginInstanceId(slot_dto.id.clone()),
                plugin: cat.descriptor.clone(),
                bypassed: slot_dto.bypassed,
                parameters: cat.parameters.clone(),
                sidechain: None,
            });
        } else {
            return Err(format!(
                "cannot save slot `{}`: plug-in `{}` is not in the scanned catalog",
                slot_dto.id, slot_dto.plugin_unique_id
            ));
        }
    }
    Ok(updated)
}

fn apply_rack_updates(
    base: &Session,
    updates: &[RackSaveDto],
    catalog: &[CatalogPlugin],
) -> Result<Session, String> {
    let mut candidate = base.clone();
    for dto in updates {
        let clamped_db = if dto.gain_db.is_finite() {
            dto.gain_db.clamp(-120.0, 24.0)
        } else {
            -120.0
        };
        let gain_db = GainDb::new(clamped_db)
            .map_err(|error| format!("invalid gain for rack `{}`: {error}", dto.id))?;
        if let Some(existing) = candidate.racks.iter_mut().find(|r| r.id.0 == dto.id) {
            let next_slots = build_updated_slots(&existing.slots, &dto.slots, catalog)?;
            existing.name.clone_from(&dto.name);
            existing.gain_db = gain_db;
            existing.muted = dto.muted;
            existing.bypassed = dto.bypassed;
            existing.slots = next_slots;
        } else {
            let (source_id, endpoint_id) = ensure_default_source_and_endpoint(&mut candidate);
            let route = allocate_next_rack_route(&candidate)?;
            let next_slots = build_updated_slots(&[], &dto.slots, catalog)?;
            let rack_id = RackId(dto.id.clone());
            candidate.rack_routes.insert(rack_id.clone(), route);
            candidate.racks.push(Rack {
                id: rack_id,
                name: dto.name.clone(),
                source_id,
                endpoint_id,
                topology: RackTopology::default(),
                gain_db,
                muted: dto.muted,
                bypassed: dto.bypassed,
                slots: next_slots,
            });
        }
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
    let model = &controller.document().model;
    let racks = model
        .racks
        .iter()
        .map(|rack| {
            let (input_label, output_label) = format_rack_route_labels(model, rack);
            RackSummaryDto {
                id: rack.id.0.clone(),
                name: rack.name.clone(),
                input_label,
                output_label,
                gain_db: rack.gain_db.get(),
                muted: rack.muted,
                bypassed: rack.bypassed,
                slots: rack
                    .slots
                    .iter()
                    .map(|slot| SlotSummaryDto {
                        id: slot.id.0.clone(),
                        plugin_unique_id: slot.plugin.identity.unique_id.clone(),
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
            }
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

#[derive(Serialize)]
struct RackRouteLabelDto {
    id: String,
    input_label: String,
    output_label: String,
}

#[tauri::command]
fn save_session(
    state: tauri::State<'_, DesktopState>,
    racks: Vec<RackSaveDto>,
) -> Result<Vec<RackRouteLabelDto>, String> {
    let catalog = {
        let runtime = state
            .runtime
            .lock()
            .map_err(|_| "runtime lock poisoned".to_owned())?;
        runtime
            .as_ref()
            .map(ProductRuntime::catalog_plugins)
            .unwrap_or_default()
    };
    let mut controller = state
        .controller
        .lock()
        .map_err(|_| "session controller lock poisoned".to_owned())?;
    let previous_model = controller.document().model.clone();
    let updated_model = apply_rack_updates(&previous_model, &racks, &catalog)?;
    if updated_model != previous_model {
        controller.document_mut().model = updated_model;
    }
    if let Err(error) = controller.save() {
        controller.document_mut().model = previous_model;
        return Err(format!("cannot save session: {error}"));
    }
    let model = &controller.document().model;
    let route_labels = model
        .racks
        .iter()
        .map(|rack| {
            let (input_label, output_label) = format_rack_route_labels(model, rack);
            RackRouteLabelDto {
                id: rack.id.0.clone(),
                input_label,
                output_label,
            }
        })
        .collect();
    Ok(route_labels)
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
    let app = tauri::Builder::default()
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
        .build(tauri_context())
        .map_err(|error| error.to_string())?;

    let exit_stop = Arc::clone(&stop);
    app.run(move |_handle, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            exit_stop.store(true, Ordering::Relaxed);
        }
    });

    stop.store(true, Ordering::Relaxed);
    let _ = poller.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use sp_model::{
        NormalizedParameters, PhysicalChannels, PluginDescriptor, PluginFingerprint,
        PluginIdentity, RackChannelRoute, Session,
    };

    use super::{RackSaveDto, SlotSaveDto, apply_rack_updates, format_rack_route_labels};
    use crate::CatalogPlugin;

    fn sample_catalog_plugin() -> CatalogPlugin {
        CatalogPlugin {
            descriptor: PluginDescriptor {
                identity: PluginIdentity {
                    vendor: "Acme".to_owned(),
                    name: "Pro-Q".to_owned(),
                    unique_id: "acme-pro-q".to_owned(),
                },
                fingerprint: PluginFingerprint {
                    algorithm: "sha256".to_owned(),
                    digest: "deadbeef".to_owned(),
                    plugin_version: "1.0.0".to_owned(),
                },
            },
            parameters: NormalizedParameters::default(),
            sidechain_capable: false,
            windows: false,
        }
    }

    #[test]
    fn apply_rack_updates_creates_valid_default_routes_and_persists_slots() {
        let session = Session::new();
        let catalog = vec![sample_catalog_plugin()];
        let updated = apply_rack_updates(
            &session,
            &[
                RackSaveDto {
                    id: "rack-1".to_owned(),
                    name: "Lead Vox".to_owned(),
                    gain_db: -3.5,
                    muted: false,
                    bypassed: false,
                    slots: vec![SlotSaveDto {
                        id: "slot-1".to_owned(),
                        plugin_unique_id: "acme-pro-q".to_owned(),
                        bypassed: true,
                    }],
                },
                RackSaveDto {
                    id: "rack-2".to_owned(),
                    name: "Keys".to_owned(),
                    gain_db: 0.0,
                    muted: false,
                    bypassed: false,
                    slots: Vec::new(),
                },
            ],
            &catalog,
        )
        .expect("new racks with distinct routes and valid catalog plugin should validate");

        assert_eq!(updated.sources.len(), 1);
        assert_eq!(updated.endpoints.len(), 1);
        assert_eq!(updated.racks.len(), 2);
        assert_eq!(updated.racks[0].slots.len(), 1);
        assert!(updated.racks[0].slots[0].bypassed);

        let (in_1, out_1) = format_rack_route_labels(&updated, &updated.racks[0]);
        assert_eq!(in_1, "In 1–2");
        assert_eq!(out_1, "Out 1–2");
        let (in_2, out_2) = format_rack_route_labels(&updated, &updated.racks[1]);
        assert_eq!(in_2, "In 3–4");
        assert_eq!(out_2, "Out 3–4");

        let mut routed = updated;
        routed.rack_routes.insert(
            routed.racks[0].id.clone(),
            RackChannelRoute {
                input: Some(PhysicalChannels::Stereo { left: 2, right: 3 }),
                output: PhysicalChannels::Stereo { left: 4, right: 5 },
            },
        );
        let (in_label, out_label) = format_rack_route_labels(&routed, &routed.racks[0]);
        assert_eq!(in_label, "In 3–4");
        assert_eq!(out_label, "Out 5–6");
    }
}
