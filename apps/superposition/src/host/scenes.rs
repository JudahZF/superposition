//! Scenes: capture, update, scope edits, and realtime recall with fades.
//!
//! A scene recalls the gain, mute, and bypass of the racks it includes, and only the plug-in
//! parameters selected for it. Opaque plug-in state is never part of a scene.

use std::collections::BTreeMap;

use serde::Serialize;
use sp_model::{
    MAX_SCENE_PARAMETER_VALUES, NormalizedValue, ParameterId, PluginParameterMetadata, PluginSlot,
    RackBypass, RackGain, RackId, RackMute, Scene, SceneId, SceneParameterTransition,
    SceneParameterValue, Session, SlotBypass,
};

use super::Host;

/// Parameters a new capture selects per plug-in by default.
const DEFAULT_PARAMETERS_PER_SLOT: usize = 2;
/// Longest scene fade.
pub(super) const FADE_MAX_MS: u32 = 10_000;

/// One parameter a scene can recall, for the scope picker.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ParameterChoice {
    pub(super) rack_id: String,
    pub(super) slot_id: String,
    pub(super) parameter_id: String,
    /// The parameter's name, or `Parameter <id>` without scanner metadata.
    pub(super) label: String,
    /// `Rack, Plug-in`.
    pub(super) location: String,
    pub(super) value: f32,
    pub(super) transition: SceneParameterTransition,
    pub(super) selected: bool,
}

/// Every automatable parameter in plug-in order, plus any the scene already recalls. Editing
/// keeps the scene's selection; a new capture (`scene` is `None`) selects the first two
/// parameters of every plug-in.
pub(super) fn parameter_choices<'a>(
    model: &Session,
    scene: Option<&Scene>,
    metadata: impl Fn(&PluginSlot) -> &'a [PluginParameterMetadata],
) -> Vec<ParameterChoice> {
    let existing: BTreeMap<_, _> = scene
        .map(|scene| scene.parameter_values.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|parameter| {
            (
                (
                    &parameter.rack_id,
                    &parameter.slot_id,
                    &parameter.parameter_id,
                ),
                parameter,
            )
        })
        .collect();
    let recallable = |parameter: &PluginParameterMetadata| {
        parameter.automatable && !parameter.read_only && !parameter.bypass
    };
    let mut choices = Vec::new();
    let mut selected = 0;
    for rack in &model.racks {
        for slot in &rack.slots {
            let location = format!("{}, {}", rack.name, slot.plugin.identity.name);
            let described = metadata(slot);
            let automatable = described
                .iter()
                .filter(|parameter| recallable(parameter))
                .map(|parameter| (ParameterId(parameter.id.to_string()), Some(parameter)));
            let prior = slot.parameters.values.keys().filter_map(|id| {
                let parameter = described
                    .iter()
                    .find(|parameter| parameter.id.to_string() == id.0);
                (existing.contains_key(&(&rack.id, &slot.id, id))
                    && !parameter.is_some_and(recallable))
                .then(|| (id.clone(), parameter))
            });
            let mut defaults = 0;
            for (id, parameter) in automatable.chain(prior.collect::<Vec<_>>()) {
                let Some(value) = slot.parameters.values.get(&id) else {
                    continue;
                };
                let prior = existing.get(&(&rack.id, &slot.id, &id));
                let pick =
                    prior.is_some() || (scene.is_none() && defaults < DEFAULT_PARAMETERS_PER_SLOT);
                let pick = pick && selected < MAX_SCENE_PARAMETER_VALUES;
                if pick {
                    defaults += 1;
                    selected += 1;
                }
                choices.push(ParameterChoice {
                    rack_id: rack.id.0.clone(),
                    slot_id: slot.id.0.clone(),
                    label: parameter.map_or_else(
                        || format!("Parameter {}", id.0),
                        |parameter| parameter.name.clone(),
                    ),
                    location: location.clone(),
                    parameter_id: id.0.clone(),
                    value: value.get(),
                    transition: prior.map_or_else(
                        || {
                            if parameter.is_some_and(|parameter| parameter.step_count > 0) {
                                SceneParameterTransition::Step
                            } else {
                                SceneParameterTransition::Ramp
                            }
                        },
                        |parameter| parameter.transition,
                    ),
                    selected: pick,
                });
            }
        }
    }
    choices
}

/// A scene of the current values: rack controls of `racks` (every rack when `None`), slot
/// bypasses of those racks, and the parameters in `scope`.
pub(super) fn snapshot_scene(
    model: &Session,
    id: SceneId,
    name: String,
    transition_ms: u32,
    racks: Option<&[RackId]>,
    scope: &[SceneParameterValue],
) -> Result<Scene, String> {
    if scope.len() > MAX_SCENE_PARAMETER_VALUES {
        return Err(format!(
            "Scene has {} selected parameters; maximum is {MAX_SCENE_PARAMETER_VALUES}",
            scope.len()
        ));
    }
    let parameter_values = scope
        .iter()
        .map(|target| {
            let value = model
                .racks
                .iter()
                .find(|rack| rack.id == target.rack_id)
                .and_then(|rack| rack.slots.iter().find(|slot| slot.id == target.slot_id))
                .and_then(|slot| slot.parameters.values.get(&target.parameter_id))
                .ok_or_else(|| {
                    format!(
                        "Scene parameter {} is no longer available",
                        target.parameter_id.0
                    )
                })?;
            Ok(SceneParameterValue {
                value: *value,
                ..target.clone()
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let included: Vec<_> = model
        .racks
        .iter()
        .filter(|rack| racks.is_none_or(|racks| racks.contains(&rack.id)))
        .collect();
    Ok(Scene {
        id,
        name,
        gains: included
            .iter()
            .map(|rack| RackGain {
                rack_id: rack.id.clone(),
                gain_db: rack.gain_db,
            })
            .collect(),
        mutes: included
            .iter()
            .map(|rack| RackMute {
                rack_id: rack.id.clone(),
                muted: rack.muted,
            })
            .collect(),
        rack_bypasses: included
            .iter()
            .map(|rack| RackBypass {
                rack_id: rack.id.clone(),
                bypassed: rack.bypassed,
            })
            .collect(),
        bypasses: included
            .iter()
            .flat_map(|rack| {
                rack.slots.iter().map(|slot| SlotBypass {
                    rack_id: rack.id.clone(),
                    slot_id: slot.id.clone(),
                    bypassed: slot.bypassed,
                })
            })
            .collect(),
        parameter_values,
        transition_ms,
    })
}

/// Racks whose controls a scene recalls.
pub(super) fn scene_racks(scene: &Scene) -> Vec<RackId> {
    scene
        .gains
        .iter()
        .map(|gain| gain.rack_id.clone())
        .collect()
}

/// What a client asks a scene to cover. `None` keeps the scene's current choice; for a new
/// scene, `None` means every rack and no parameters.
#[derive(Default)]
pub(super) struct SceneScope {
    pub(super) name: Option<String>,
    pub(super) transition_ms: Option<u32>,
    pub(super) racks: Option<Vec<RackId>>,
    pub(super) parameters: Option<Vec<SceneParameterValue>>,
}

impl Host {
    pub(super) fn scene_index(&self, scene_id: &str) -> Result<usize, String> {
        self.controller
            .document()
            .model
            .scenes
            .iter()
            .position(|scene| scene.id.0 == scene_id)
            .ok_or_else(|| format!("scene `{scene_id}` does not exist"))
    }

    /// The scope picker's rows for a new scene, or for an existing one.
    pub(super) fn scene_parameter_choices(
        &self,
        scene_id: Option<&str>,
    ) -> Result<Vec<ParameterChoice>, String> {
        let model = &self.controller.document().model;
        let scene = scene_id
            .map(|id| self.scene_index(id).map(|index| &model.scenes[index]))
            .transpose()?;
        let product = self.product.as_ref().ok();
        Ok(parameter_choices(model, scene, |slot| {
            product.map_or(&[], |product| product.scene_parameter_metadata(slot))
        }))
    }

    /// Captures a new scene of the current values.
    pub(super) fn capture_scene(&mut self, scope: SceneScope) -> Result<SceneId, String> {
        let model = &self.controller.document().model;
        if model.scenes.len() >= sp_model::MAX_SCENES {
            return Err(format!(
                "A session supports at most {} scenes",
                sp_model::MAX_SCENES
            ));
        }
        let sequence = (1..=model.scenes.len() + 1)
            .find(|number| {
                !model
                    .scenes
                    .iter()
                    .any(|scene| scene.id.0 == format!("scene-{number}"))
            })
            .ok_or("no free scene identifier")?;
        let id = SceneId(format!("scene-{sequence}"));
        let draft = Scene {
            id: id.clone(),
            name: scope
                .name
                .unwrap_or_else(|| format!("Scene {}", model.scenes.len() + 1)),
            transition_ms: scope.transition_ms.unwrap_or(self.fade_ms),
            gains: Vec::new(),
            mutes: Vec::new(),
            rack_bypasses: Vec::new(),
            bypasses: Vec::new(),
            parameter_values: scope.parameters.unwrap_or_default(),
        };
        self.commit_scene(draft, scope.racks.as_deref(), None)?;
        Ok(id)
    }

    /// Re-captures a scene's current values, keeping its racks and parameters.
    pub(super) fn update_scene(&mut self, scene_id: &str) -> Result<(), String> {
        let index = self.scene_index(scene_id)?;
        let existing = self.controller.document().model.scenes[index].clone();
        let racks = scene_racks(&existing);
        let name = existing.name.clone();
        self.commit_scene(existing, Some(&racks), Some(index))?;
        self.set_status(format!("Scene {name} updated from current values"));
        Ok(())
    }

    /// Renames a scene or changes its fade in place. A new rack or parameter scope re-captures
    /// the scene from current values, as a capture would.
    pub(super) fn edit_scene(&mut self, scene_id: &str, scope: SceneScope) -> Result<(), String> {
        let index = self.scene_index(scene_id)?;
        let mut scene = self.controller.document().model.scenes[index].clone();
        if let Some(name) = scope.name {
            scene.name = name;
        }
        if let Some(transition_ms) = scope.transition_ms {
            scene.transition_ms = transition_ms;
        }
        if scope.racks.is_none() && scope.parameters.is_none() {
            check_scene_fields(&scene)?;
            self.controller.document_mut().model.scenes[index] = scene;
            self.publish_live_scenes()?;
            self.set_status("Scene updated");
            return Ok(());
        }
        let racks = scope.racks.unwrap_or_else(|| scene_racks(&scene));
        if let Some(parameters) = scope.parameters {
            scene.parameter_values = parameters;
        }
        self.commit_scene(scene, Some(&racks), Some(index))?;
        self.set_status("Scene captured. Only the selected plug-in parameters are recalled.");
        Ok(())
    }

    /// Snapshots `scope` from current values (live worker values for its parameters) and stores
    /// it as a new scene or over scene `index`. Nothing changes on failure.
    fn commit_scene(
        &mut self,
        scope: Scene,
        racks: Option<&[RackId]>,
        index: Option<usize>,
    ) -> Result<(), String> {
        check_scene_fields(&scope)?;
        let mut staged_model = self.controller.document().model.clone();
        let result = (|| {
            let mut scene = snapshot_scene(
                &staged_model,
                scope.id,
                scope.name,
                scope.transition_ms,
                racks,
                &scope.parameter_values,
            )?;
            if !scene.parameter_values.is_empty() {
                let product = self.product.as_mut().map_err(
                    |_| "Plug-in workers are unavailable; cannot capture current parameter values",
                )?;
                product.capture_scene_parameters(&mut staged_model, &mut scene)?;
            }
            let scene_index = index.unwrap_or(staged_model.scenes.len());
            if let Some(index) = index {
                *staged_model
                    .scenes
                    .get_mut(index)
                    .ok_or("Scene no longer exists")? = scene;
            } else {
                staged_model.scenes.push(scene);
            }
            staged_model.validate().map_err(|error| error.to_string())?;
            Ok::<usize, String>(scene_index)
        })();
        let scene_index = result.map_err(|error| format!("Could not capture scene: {error}"))?;
        self.controller.document_mut().model = staged_model;
        self.current_scene = Some(scene_index);
        self.publish_live_scenes()?;
        self.set_status("Scene captured. Only the selected plug-in parameters are recalled.");
        Ok(())
    }

    /// Sends the session's scenes to the running engine.
    pub(super) fn publish_live_scenes(&mut self) -> Result<(), String> {
        if let Some(control) = self.product_control.as_mut()
            && !control.publish_scenes(&self.controller.document().model)
        {
            let message = "The scene change is saved but not live yet. The engine is still applying the last one; try again.";
            self.show_fault(message);
            return Err(message.to_owned());
        }
        Ok(())
    }

    /// Sets the fade for new scenes. The active scene's transition follows it.
    pub(super) fn set_fade(&mut self, fade_ms: u32) -> Result<(), String> {
        if fade_ms > FADE_MAX_MS {
            return Err(format!("A fade lasts at most {FADE_MAX_MS} ms"));
        }
        self.fade_ms = fade_ms;
        if let Some(index) = self.current_scene
            && let Some(scene) = self.controller.document_mut().model.scenes.get_mut(index)
        {
            scene.transition_ms = fade_ms;
            self.publish_live_scenes()?;
        }
        Ok(())
    }

    /// Triggers a scene in the engine, which fades to it in realtime, and mirrors its values in
    /// the session.
    pub(super) fn recall_scene(&mut self, scene_id: &str) -> Result<(), String> {
        let scene_index = self.scene_index(scene_id)?;
        if !self.online {
            return Err("Start the engine to recall a scene".to_owned());
        }
        if !self
            .product_control
            .as_mut()
            .is_some_and(|control| control.trigger_scene(scene_index))
        {
            return Err("Scene trigger queue is unavailable".to_owned());
        }
        self.apply_scene_snapshot(scene_index);
        let scene = &self.controller.document().model.scenes[scene_index];
        let message = format!(
            "Scene {} recalled over {} ms",
            scene.name, scene.transition_ms
        );
        self.set_status(message);
        Ok(())
    }

    /// Writes a recalled scene's values into the session and the workers' rack snapshots.
    fn apply_scene_snapshot(&mut self, scene_index: usize) {
        let Some(scene) = self
            .controller
            .document()
            .model
            .scenes
            .get(scene_index)
            .cloned()
        else {
            return;
        };
        self.fade_ms = scene.transition_ms;
        let model = &mut self.controller.document_mut().model;
        for gain in scene.gains {
            if let Some(rack) = model.racks.iter_mut().find(|rack| rack.id == gain.rack_id) {
                rack.gain_db = gain.gain_db;
            }
        }
        for mute in scene.mutes {
            if let Some(rack) = model.racks.iter_mut().find(|rack| rack.id == mute.rack_id) {
                rack.muted = mute.muted;
            }
        }
        for bypass in scene.rack_bypasses {
            if let Some(rack) = model
                .racks
                .iter_mut()
                .find(|rack| rack.id == bypass.rack_id)
            {
                rack.bypassed = bypass.bypassed;
            }
        }
        for bypass in scene.bypasses {
            if let Some(slot) = model
                .racks
                .iter_mut()
                .find(|rack| rack.id == bypass.rack_id)
                .and_then(|rack| rack.slots.iter_mut().find(|slot| slot.id == bypass.slot_id))
            {
                slot.bypassed = bypass.bypassed;
            }
        }
        for parameter in scene.parameter_values {
            if let Some(slot) = model
                .racks
                .iter_mut()
                .find(|rack| rack.id == parameter.rack_id)
                .and_then(|rack| {
                    rack.slots
                        .iter_mut()
                        .find(|slot| slot.id == parameter.slot_id)
                })
            {
                slot.parameters
                    .values
                    .insert(parameter.parameter_id, parameter.value);
            }
        }
        if let Ok(product) = self.product.as_mut() {
            for (rack_index, rack) in model.racks.iter().enumerate() {
                product.update_rack_snapshot(rack_index, rack);
            }
        }
        self.current_scene = Some(scene_index);
    }

    /// Follows scenes the engine recalled by itself, such as from MIDI Program Change.
    pub(super) fn poll_realtime_scene(&mut self) {
        let scene = self
            .telemetry
            .as_ref()
            .and_then(|telemetry| telemetry.current_scene());
        if let Some(scene) = scene
            && Some(scene) != self.current_scene
        {
            self.apply_scene_snapshot(scene);
        }
    }
}

fn check_scene_fields(scene: &Scene) -> Result<(), String> {
    if scene.name.trim().is_empty() {
        return Err("A scene name cannot be empty".to_owned());
    }
    if scene.transition_ms > FADE_MAX_MS {
        return Err(format!("A fade lasts at most {FADE_MAX_MS} ms"));
    }
    Ok(())
}

/// A client's parameter selection as scene targets. Values are captured at commit.
pub(super) fn scope_parameter(
    rack_id: String,
    slot_id: String,
    parameter_id: String,
    transition: SceneParameterTransition,
) -> SceneParameterValue {
    SceneParameterValue {
        rack_id: RackId(rack_id),
        slot_id: sp_model::PluginInstanceId(slot_id),
        parameter_id: ParameterId(parameter_id),
        value: NormalizedValue(0.0),
        transition,
    }
}
