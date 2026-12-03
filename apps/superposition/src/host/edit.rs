//! Rack, slot, route, sidechain, page, and hot plug-in edits. Each edit changes the session
//! first, then the runtime: live while audio runs (untouched racks keep playing), otherwise by
//! reloading workers.

use std::collections::BTreeSet;

use sp_model::{
    ChannelLayout, Endpoint, EndpointId, MAX_PAGES, MAX_RACKS, MAX_SLOTS_PER_RACK, PageId,
    PhysicalChannels, PluginInstanceId, PluginSlot, Rack, RackChannelRoute, RackId, RackPage,
    RackTopology, Session, SlotSidechain, Source, SourceId,
};

use super::Host;
use crate::{RackPlan, SlotEdit};

impl Host {
    fn rack_ids(&self) -> Vec<RackId> {
        self.controller
            .document()
            .model
            .racks
            .iter()
            .map(|rack| rack.id.clone())
            .collect()
    }

    /// Adds an empty rack on the next free channels of the selected devices, and to `page` if
    /// given.
    pub(super) fn add_rack(&mut self, page: Option<&str>) -> Result<RackId, String> {
        let session = &self.controller.document().model;
        if session.racks.len() >= MAX_RACKS {
            return Err(format!("Rack limit reached ({MAX_RACKS})"));
        }
        let page = page
            .map(|page| {
                session
                    .pages
                    .iter()
                    .position(|candidate| candidate.id.0 == page)
                    .ok_or_else(|| format!("page `{page}` does not exist"))
            })
            .transpose()?;
        let route = new_rack_route(
            session,
            self.device_channels(true),
            self.device_channels(false),
        )?;
        // Each rack, source, and endpoint rules out at most one index.
        let index = (1..=3 * MAX_RACKS + 1)
            .find(|index| {
                !session
                    .racks
                    .iter()
                    .any(|rack| rack.id.0 == format!("rack-{index}"))
                    && !session
                        .sources
                        .iter()
                        .any(|source| source.id.0 == format!("input-{index}"))
                    && !session
                        .endpoints
                        .iter()
                        .any(|endpoint| endpoint.id.0 == format!("output-{index}"))
            })
            .ok_or("no free rack identifier")?;
        let before = self.rack_ids();
        let source_id = SourceId(format!("input-{index}"));
        let endpoint_id = EndpointId(format!("output-{index}"));
        let rack_id = RackId(format!("rack-{index}"));
        let model = &mut self.controller.document_mut().model;
        model.sources.push(Source {
            id: source_id.clone(),
            name: format!("Input {index}"),
            layout: ChannelLayout::Mono,
        });
        model.endpoints.push(Endpoint {
            id: endpoint_id.clone(),
            name: format!("Output {index}"),
            layout: ChannelLayout::Stereo,
        });
        model.rack_routes.insert(rack_id.clone(), route);
        model.racks.push(Rack {
            id: rack_id.clone(),
            name: format!("Rack {index}"),
            source_id,
            endpoint_id,
            topology: RackTopology::Serial,
            gain_db: sp_model::GainDb::default(),
            muted: false,
            bypassed: false,
            slots: Vec::new(),
        });
        if let Some(page) = page {
            model.pages[page].racks.push(rack_id.clone());
        }
        self.apply_rack_edit(&before, &[])?;
        self.set_status("Rack added. Choose a plug-in after scanning.");
        Ok(rack_id)
    }

    /// Moves a rack to `to` in session order. Every rack keeps playing.
    pub(super) fn move_rack(&mut self, rack_id: &str, to: usize) -> Result<(), String> {
        let from = self.rack_index(rack_id)?;
        let racks = self.controller.document().model.racks.len();
        if to >= racks {
            return Err(format!("rack position {to} is out of range"));
        }
        if from == to {
            return Ok(());
        }
        let before = self.rack_ids();
        let racks = &mut self.controller.document_mut().model.racks;
        let moved = racks.remove(from);
        racks.insert(to, moved);
        self.apply_rack_edit(&before, &[])?;
        self.set_status("Rack order updated");
        Ok(())
    }

    /// Removes a rack and every reference to it. Other racks keep playing; racks whose
    /// sidechain came from it lose that sidechain and reload.
    pub(super) fn remove_rack(&mut self, rack_id: &str) -> Result<(), String> {
        let index = self.rack_index(rack_id)?;
        let before = self.rack_ids();
        let model = &mut self.controller.document_mut().model;
        let rack = model.racks.remove(index);
        if model
            .racks
            .iter()
            .all(|remaining| remaining.source_id != rack.source_id)
        {
            model.sources.retain(|source| source.id != rack.source_id);
        }
        if model
            .racks
            .iter()
            .all(|remaining| remaining.endpoint_id != rack.endpoint_id)
        {
            model
                .endpoints
                .retain(|endpoint| endpoint.id != rack.endpoint_id);
        }
        for scene in &mut model.scenes {
            scene.gains.retain(|value| value.rack_id != rack.id);
            scene.mutes.retain(|value| value.rack_id != rack.id);
            scene.rack_bypasses.retain(|value| value.rack_id != rack.id);
            scene.bypasses.retain(|value| value.rack_id != rack.id);
            scene
                .parameter_values
                .retain(|value| value.rack_id != rack.id);
        }
        model
            .midi_mappings
            .retain(|mapping| mapping.target.rack_id != rack.id);
        model.rack_routes.remove(&rack.id);
        for page in &mut model.pages {
            page.racks.retain(|id| *id != rack.id);
        }
        model.hot_plugins.retain(|pin| pin.rack_id != rack.id);
        let removed_source = Some(SlotSidechain::RackOutput(rack.id.clone()));
        let mut rebuilt = Vec::new();
        for other in &mut model.racks {
            for slot in &mut other.slots {
                if slot.sidechain == removed_source {
                    slot.sidechain = None;
                    rebuilt.push(other.id.clone());
                }
            }
        }
        rebuilt.dedup();
        self.apply_rack_edit(&before, &rebuilt)?;
        self.set_status("Rack removed. Other racks kept playing.");
        Ok(())
    }

    /// Sends new rack output controls to the engine, then commits them to the session. A full
    /// control queue changes nothing.
    pub(super) fn set_rack_controls(
        &mut self,
        rack_id: &str,
        gain_db: f32,
        muted: bool,
        bypassed: bool,
    ) -> Result<(), String> {
        let rack_index = self.rack_index(rack_id)?;
        let gain_db = sp_model::GainDb::new(gain_db)
            .map_err(|_| "Rack gain must be between -120 and +24 dB".to_owned())?;
        if self.online {
            let control = self
                .product_control
                .as_mut()
                .ok_or("Rack control queue is unavailable")?;
            let gain = 10.0_f32.powf(gain_db.get() / 20.0);
            if !control.set_rack_controls(rack_index, gain, muted, bypassed) {
                return Err("Rack control queue is full".to_owned());
            }
        }
        let rack = &mut self.controller.document_mut().model.racks[rack_index];
        rack.gain_db = gain_db;
        rack.muted = muted;
        rack.bypassed = bypassed;
        if let Ok(product) = self.product.as_mut() {
            product.update_rack_snapshot(rack_index, rack);
        }
        Ok(())
    }

    pub(super) fn rename_rack(&mut self, rack_id: &str, name: &str) -> Result<(), String> {
        let index = self.rack_index(rack_id)?;
        let name = name.trim();
        if name.is_empty() {
            return Err("A rack name cannot be empty".to_owned());
        }
        if self.controller.document().model.racks[index].name != name {
            name.clone_into(&mut self.controller.document_mut().model.racks[index].name);
            self.set_status("Rack renamed");
        }
        Ok(())
    }

    /// Re-routes a rack. While audio runs, the route must fit the running devices: a channel
    /// the device lacks would silence every callback. Every rack keeps playing.
    pub(super) fn set_rack_route(
        &mut self,
        rack_id: &str,
        route: RackChannelRoute,
    ) -> Result<(), String> {
        let index = self.rack_index(rack_id)?;
        if self.online && !self.route_fits(route) {
            return Err(
                "That channel is not on the running audio device. The route is unchanged."
                    .to_owned(),
            );
        }
        let mut candidate = self.controller.document().model.clone();
        candidate
            .rack_routes
            .insert(candidate.racks[index].id.clone(), route);
        candidate
            .validate()
            .map_err(|error| format!("Invalid route: {error}"))?;
        let before = self.rack_ids();
        self.controller.document_mut().model = candidate;
        self.apply_rack_edit(&before, &[])?;
        self.set_status("Rack route updated");
        Ok(())
    }

    /// Preloads or reloads one rack's worker with its current plug-ins.
    pub(super) fn load_rack(&mut self, rack_id: &str) -> Result<(), String> {
        let rack_index = self.rack_index(rack_id)?;
        if self.product_control.is_some() {
            let before = self.rack_ids();
            let rebuilt = [before[rack_index].clone()];
            self.apply_rack_edit(&before, &rebuilt)?;
            self.set_status("Rack reloaded. Other racks kept playing.");
            return Ok(());
        }
        self.load_rack_stopped(rack_index)
    }

    /// Retries a rack whose worker restart failed, with fresh plug-in state.
    pub(super) fn retry_rack_restart(&mut self, rack_id: &str) -> Result<(), String> {
        let rack_index = self.rack_index(rack_id)?;
        self.product_mut()?
            .retry_planned_maintenance(rack_index)
            .map_err(|error| format!("Rack restart retry failed: {error}"))?;
        self.set_status("Retrying the rack restart with fresh plug-in state");
        Ok(())
    }

    /// Appends a catalog build to a rack and reloads that rack.
    pub(super) fn add_plugin(
        &mut self,
        rack_id: &str,
        build_id: &str,
    ) -> Result<PluginInstanceId, String> {
        let rack_index = self.rack_index(rack_id)?;
        let plugin = self
            .catalog
            .iter()
            .find(|plugin| build_id_of(&plugin.descriptor) == build_id)
            .cloned()
            .ok_or_else(|| format!("`{build_id}` is not in the scanned catalog"))?;
        let rack = &mut self.controller.document_mut().model.racks[rack_index];
        if rack.slots.len() >= MAX_SLOTS_PER_RACK {
            return Err(format!("Rack plug-in limit reached ({MAX_SLOTS_PER_RACK})"));
        }
        let id = (rack.slots.len() + 1..=rack.slots.len() + 1 + MAX_SLOTS_PER_RACK)
            .map(|sequence| PluginInstanceId(format!("{}-slot-{sequence}", rack.id.0)))
            .find(|id| rack.slots.iter().all(|slot| slot.id != *id))
            .ok_or("no free slot identifier")?;
        let name = plugin.descriptor.identity.name.clone();
        let rack_name = rack.name.clone();
        rack.slots.push(PluginSlot {
            id: id.clone(),
            plugin: plugin.descriptor,
            bypassed: false,
            parameters: plugin.parameters,
            sidechain: None,
        });
        let slot = rack.slots.len() - 1;
        self.reload_rack_after_edit(rack_index, SlotEdit::Add(slot))?;
        self.set_status(format!("{name} added to {rack_name}. The rack reloaded."));
        Ok(id)
    }

    /// Swaps two slots of a rack.
    pub(super) fn swap_slots(
        &mut self,
        rack_id: &str,
        from: usize,
        to: usize,
    ) -> Result<(), String> {
        let rack_index = self.rack_index(rack_id)?;
        let rack = &mut self.controller.document_mut().model.racks[rack_index];
        if from >= rack.slots.len() || to >= rack.slots.len() {
            return Err("slot position is out of range".to_owned());
        }
        if from == to {
            return Ok(());
        }
        rack.slots.swap(from, to);
        self.reload_rack_after_edit(rack_index, SlotEdit::Swap(from, to))
    }

    /// Removes a slot and every scene, MIDI, and hot plug-in reference to it.
    pub(super) fn remove_slot(&mut self, rack_id: &str, slot_id: &str) -> Result<(), String> {
        let (rack_index, slot) = self.slot_index(rack_id, slot_id)?;
        let model = &mut self.controller.document_mut().model;
        let rack = &mut model.racks[rack_index];
        let removed = rack.slots.remove(slot);
        let rack_id = rack.id.clone();
        for scene in &mut model.scenes {
            scene
                .bypasses
                .retain(|value| value.rack_id != rack_id || value.slot_id != removed.id);
            scene
                .parameter_values
                .retain(|value| value.rack_id != rack_id || value.slot_id != removed.id);
        }
        model.midi_mappings.retain(|mapping| {
            mapping.target.rack_id != rack_id || mapping.target.slot_id != removed.id
        });
        model
            .hot_plugins
            .retain(|pin| pin.rack_id != rack_id || pin.slot_id != removed.id);
        self.reload_rack_after_edit(rack_index, SlotEdit::Remove(slot))
    }

    /// Applies a slot edit already made to the model. While audio runs, the rack's worker
    /// changes in place so its other plug-ins keep playing; if it cannot, only this rack's
    /// worker restarts.
    fn reload_rack_after_edit(&mut self, rack_index: usize, edit: SlotEdit) -> Result<(), String> {
        if let Some(control) = self.product_control.as_mut() {
            if !control.changes_applied() {
                return self.fail_edit(
                    "The previous rack change is still being applied. Try again.".to_owned(),
                );
            }
            let rack = self.controller.document().model.racks[rack_index].clone();
            let before = self.rack_ids();
            let in_place = match self
                .product_mut()
                .and_then(|product| product.edit_slot_live(rack_index, &rack, edit))
            {
                Ok(in_place) => in_place,
                Err(error) => return self.fail_edit(error),
            };
            // Every rack is kept after an in-place edit; the graph and scenes pick up the new
            // slot layout at the next block.
            let rebuilt: Vec<RackId> = (!in_place).then(|| rack.id.clone()).into_iter().collect();
            self.apply_rack_edit(&before, &rebuilt)?;
            self.set_status(if in_place {
                "Rack updated. Its other plug-ins kept playing."
            } else {
                "Rack reloaded. Other racks kept playing."
            });
            return Ok(());
        }
        if self.controller.document().model.racks[rack_index]
            .slots
            .is_empty()
        {
            if let Ok(product) = self.product.as_mut() {
                product.unload_rack(rack_index);
            }
            self.set_status("Rack updated");
            return Ok(());
        }
        self.load_rack_stopped(rack_index)
    }

    /// Records a fault for an edit the session already holds but the runtime did not apply.
    fn fail_edit(&mut self, error: String) -> Result<(), String> {
        self.show_fault(error.clone());
        Err(error)
    }

    /// Applies a rack layout edit already made to the model. `before` lists rack IDs in their
    /// previous order and `rebuilt` names racks whose plug-in chain changed.
    ///
    /// While audio runs, untouched racks keep playing and only `rebuilt` or new racks restart;
    /// stopped audio reloads every worker.
    fn apply_rack_edit(&mut self, before: &[RackId], rebuilt: &[RackId]) -> Result<(), String> {
        let result = if self.product_control.is_some() {
            self.apply_rack_edit_live(before, rebuilt)
        } else {
            self.rebuild_all_workers_stopped()
        };
        result.or_else(|error| self.fail_edit(error))
    }

    fn apply_rack_edit_live(
        &mut self,
        before: &[RackId],
        rebuilt: &[RackId],
    ) -> Result<(), String> {
        self.sync_worker_parameters()?;
        let model = self.controller.document().model.clone();
        let plan: Vec<RackPlan> = model
            .racks
            .iter()
            .map(|rack| match before.iter().position(|id| *id == rack.id) {
                Some(from) if !rebuilt.contains(&rack.id) => RackPlan::Keep(from),
                from => RackPlan::Rebuild(from),
            })
            .collect();
        let mut saved_states = Vec::with_capacity(model.racks.len());
        for (rack, step) in model.racks.iter().zip(&plan) {
            let mut states = self.saved_states(rack)?;
            // A rebuilt rack keeps each surviving plug-in's live state.
            if let RackPlan::Rebuild(Some(from)) = step {
                let live = self.product_mut()?.capture_rack_states(*from)?;
                prefer_live_states(rack, &mut states, &live);
            }
            saved_states.push(states);
        }
        let control = self
            .product_control
            .as_mut()
            .ok_or("Live control is unavailable")?;
        let product = self.product.as_mut().map_err(|error| error.clone())?;
        product.publish_live_topology(control, &model, &plan, &saved_states)?;
        self.midi_learn =
            sp_midi::MidiLearnController::from_table(sp_audio_io::product_midi_mappings(&model));
        self.last_rack_latency = [u32::MAX; MAX_RACKS];
        Ok(())
    }

    /// Reloads mixed racks whose plug-ins asked for a planned restart, keeping their live states.
    pub(super) fn reload_requested_racks(&mut self) {
        let Ok(product) = self.product.as_mut() else {
            return;
        };
        let reloads = product.take_rack_reloads();
        if reloads.is_empty() {
            return;
        }
        let racks = self.rack_ids();
        let rebuilt: Vec<RackId> = reloads
            .iter()
            .filter_map(|&index| racks.get(index).cloned())
            .collect();
        // A failure is already recorded as a fault.
        let _ = self.apply_rack_edit(&racks, &rebuilt);
    }

    fn rebuild_all_workers_stopped(&mut self) -> Result<(), String> {
        self.sync_worker_parameters()
            .map_err(|error| format!("Could not preserve plug-in parameters: {error}"))?;
        let mut live_states = Vec::new();
        if let Ok(product) = self.product.as_mut() {
            for rack_index in 0..MAX_RACKS {
                live_states.extend(
                    product
                        .capture_rack_states(rack_index)
                        .map_err(|error| format!("Could not preserve plug-in state: {error}"))?,
                );
            }
        }
        let racks = self.controller.document().model.racks.clone();
        let mut saved_states = racks
            .iter()
            .map(|rack| self.saved_states(rack))
            .collect::<Result<Vec<_>, _>>()?;
        for (rack, states) in racks.iter().zip(&mut saved_states) {
            prefer_live_states(rack, states, &live_states);
        }
        let Ok(product) = self.product.as_mut() else {
            return Ok(());
        };
        product.unload_all_racks();
        for (rack_index, (rack, states)) in racks.iter().zip(&saved_states).enumerate() {
            if !rack.slots.is_empty() {
                product
                    .load_rack(rack_index, rack, states)
                    .map_err(|error| {
                        format!("Rack {} could not reload: {error}", rack_index + 1)
                    })?;
            }
        }
        Ok(())
    }

    fn load_rack_stopped(&mut self, rack_index: usize) -> Result<(), String> {
        self.sync_worker_parameters()
            .map_err(|error| format!("Could not preserve plug-in parameters: {error}"))?;
        let live_states = match self.product.as_mut() {
            Ok(product) => product
                .capture_rack_states(rack_index)
                .map_err(|error| format!("Could not preserve plug-in state: {error}"))?,
            Err(_) => Vec::new(),
        };
        let rack = self.controller.document().model.racks[rack_index].clone();
        let mut saved_states = self.saved_states(&rack)?;
        prefer_live_states(&rack, &mut saved_states, &live_states);
        self.product_mut()
            .and_then(|product| product.load_rack(rack_index, &rack, &saved_states))
            .map_err(|error| format!("Rack load failed: {error}"))?;
        self.set_status("Rack worker ready");
        Ok(())
    }

    pub(super) fn set_slot_bypass(
        &mut self,
        rack_id: &str,
        slot_id: &str,
        bypassed: bool,
    ) -> Result<(), String> {
        let (rack_index, slot) = self.slot_index(rack_id, slot_id)?;
        if let Ok(product) = self.product.as_mut()
            && product.worker_running(rack_index)
        {
            product
                .set_slot_bypass(rack_index, slot, bypassed)
                .map_err(|error| format!("Bypass failed: {error}"))?;
        }
        self.controller.document_mut().model.racks[rack_index].slots[slot].bypassed = bypassed;
        self.set_status(if bypassed {
            "Plug-in bypassed"
        } else {
            "Plug-in enabled"
        });
        Ok(())
    }

    /// Whether a slot's installed build declares a stereo aux input usable as a sidechain.
    pub(super) fn accepts_sidechain(&self, slot: &PluginSlot) -> bool {
        self.catalog.iter().any(|plugin| {
            plugin.sidechain_capable
                && plugin.descriptor.identity.unique_id == slot.plugin.identity.unique_id
                && plugin.descriptor.fingerprint.digest == slot.plugin.fingerprint.digest
        })
    }

    /// Sets a slot's sidechain to a physical input pair (same block), another rack's post-fader
    /// output (one block late), or none, and reloads its rack like a topology edit.
    pub(super) fn set_slot_sidechain(
        &mut self,
        rack_id: &str,
        slot_id: &str,
        sidechain: Option<SlotSidechain>,
    ) -> Result<(), String> {
        let (rack_index, slot) = self.slot_index(rack_id, slot_id)?;
        let model = &self.controller.document().model;
        let model_slot = &model.racks[rack_index].slots[slot];
        if model_slot.sidechain == sidechain {
            return Ok(());
        }
        if sidechain.is_some() && !self.accepts_sidechain(model_slot) {
            return Err(format!(
                "{} has no sidechain input",
                model_slot.plugin.identity.name
            ));
        }
        if let Some(SlotSidechain::PhysicalInput(channels)) = sidechain
            && self.online
            && !super::audio::physical_channels_fit(channels, self.device_channels(true))
        {
            return Err(
                "That input pair is not on the running audio device. The sidechain is unchanged."
                    .to_owned(),
            );
        }
        let name = model_slot.plugin.identity.name.clone();
        let mut candidate = model.clone();
        candidate.racks[rack_index].slots[slot].sidechain = sidechain;
        candidate
            .validate()
            .map_err(|error| format!("Invalid sidechain: {error}"))?;
        let before = self.rack_ids();
        let rebuilt = [before[rack_index].clone()];
        self.controller.document_mut().model = candidate;
        self.apply_rack_edit(&before, &rebuilt)?;
        self.set_status(format!("Sidechain for {name} updated. The rack reloaded."));
        Ok(())
    }

    /// Opens a slot's plug-in editor as a native window, or brings an open one to the front.
    pub(super) fn open_editor(&mut self, rack_id: &str, slot_id: &str) -> Result<(), String> {
        let (rack, slot) = self.slot_index(rack_id, slot_id)?;
        if self.slot_state(rack, slot) == super::api::SlotState::Missing {
            let name = &self.controller.document().model.racks[rack].slots[slot]
                .plugin
                .identity
                .name;
            return Err(format!(
                "{name} is not available on this machine. The slot keeps its saved state until you replace it."
            ));
        }
        let running = self.online;
        self.product_mut()?
            .begin_native_editor(rack, slot, running, None)?;
        self.set_status("Opening the plug-in editor");
        Ok(())
    }

    /// Closes a slot's editor window as its close button would.
    pub(super) fn close_editor(&mut self, rack_id: &str, slot_id: &str) -> Result<(), String> {
        let (rack, slot) = self.slot_index(rack_id, slot_id)?;
        let running = self.online;
        let product = self.product_mut()?;
        if product.editor_open(rack, slot) {
            product.set_native_editor_open(rack, slot, false, running)?;
        }
        Ok(())
    }

    /// Pins a slot to the hot plug-ins rail, or unpins it.
    pub(super) fn set_hot_plugin(
        &mut self,
        rack_id: &str,
        slot_id: &str,
        pinned: bool,
    ) -> Result<(), String> {
        let (rack, slot) = self.slot_index(rack_id, slot_id)?;
        let model = &self.controller.document().model;
        let pin = sp_model::HotPlugin {
            rack_id: model.racks[rack].id.clone(),
            slot_id: model.racks[rack].slots[slot].id.clone(),
        };
        let position = model.hot_plugins.iter().position(|pinned| *pinned == pin);
        match (pinned, position) {
            (true, None) => {
                if model.hot_plugins.len() >= sp_model::MAX_HOT_PLUGINS {
                    return Err(format!(
                        "Hot plug-ins are full ({}). Unpin one first.",
                        sp_model::MAX_HOT_PLUGINS
                    ));
                }
                self.controller.document_mut().model.hot_plugins.push(pin);
                self.set_status("Plug-in pinned to hot plug-ins");
            }
            (false, Some(position)) => {
                self.controller
                    .document_mut()
                    .model
                    .hot_plugins
                    .remove(position);
                self.set_status("Plug-in unpinned");
            }
            _ => {}
        }
        Ok(())
    }

    fn page_index(&self, page_id: &str) -> Result<usize, String> {
        self.controller
            .document()
            .model
            .pages
            .iter()
            .position(|page| page.id.0 == page_id)
            .ok_or_else(|| format!("page `{page_id}` does not exist"))
    }

    /// Adds a page, named `Page n` unless named, holding `racks`.
    pub(super) fn add_page(
        &mut self,
        name: Option<&str>,
        racks: &[String],
    ) -> Result<PageId, String> {
        let model = &self.controller.document().model;
        if model.pages.len() >= MAX_PAGES {
            return Err(format!("Page limit reached ({MAX_PAGES})"));
        }
        let number = (1..=MAX_PAGES)
            .find(|number| {
                !model
                    .pages
                    .iter()
                    .any(|page| page.id.0 == format!("page-{number}"))
            })
            .ok_or("no free page identifier")?;
        let racks = racks
            .iter()
            .map(|id| {
                self.rack_index(id)
                    .map(|index| model.racks[index].id.clone())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let name = name
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map_or_else(|| format!("Page {}", model.pages.len() + 1), str::to_owned);
        let id = PageId(format!("page-{number}"));
        self.controller.document_mut().model.pages.push(RackPage {
            id: id.clone(),
            name,
            racks,
        });
        self.set_status("Page added");
        Ok(id)
    }

    /// Removes a page. Its racks stay in the session.
    pub(super) fn remove_page(&mut self, page_id: &str) -> Result<(), String> {
        let page = self.page_index(page_id)?;
        self.controller.document_mut().model.pages.remove(page);
        self.set_status("Page removed. Its racks stay in the session.");
        Ok(())
    }

    pub(super) fn rename_page(&mut self, page_id: &str, name: &str) -> Result<(), String> {
        let page = self.page_index(page_id)?;
        let name = name.trim();
        if name.is_empty() {
            return Err("A page name cannot be empty".to_owned());
        }
        name.clone_into(&mut self.controller.document_mut().model.pages[page].name);
        Ok(())
    }

    /// Adds a rack to a page or takes it off. Audio and routing do not change.
    pub(super) fn set_page_rack(
        &mut self,
        page_id: &str,
        rack_id: &str,
        included: bool,
    ) -> Result<(), String> {
        let page = self.page_index(page_id)?;
        let rack = self.controller.document().model.racks[self.rack_index(rack_id)?]
            .id
            .clone();
        let racks = &self.controller.document().model.pages[page].racks;
        match (included, racks.iter().position(|id| *id == rack)) {
            (true, None) => self.controller.document_mut().model.pages[page]
                .racks
                .push(rack),
            (false, Some(position)) => {
                self.controller.document_mut().model.pages[page]
                    .racks
                    .remove(position);
            }
            _ => {}
        }
        Ok(())
    }
}

/// Replaces saved states with live captures of the same instance and build.
fn prefer_live_states(
    rack: &Rack,
    states: &mut [Option<sp_session::CapturedPluginState>],
    live: &[sp_session::CapturedPluginState],
) {
    for (slot, state) in rack.slots.iter().zip(states) {
        if let Some(captured) = live.iter().find(|live| {
            live.instance_id == slot.id.0
                && live.metadata.fingerprint == slot.plugin.fingerprint.digest
        }) {
            *state = Some(captured.clone());
        }
    }
}

/// Catalog build identity: the VST3 class ID and the bundle fingerprint. A native and a
/// Windows build of one class share the class ID but not the fingerprint.
pub(super) fn build_id_of(descriptor: &sp_model::PluginDescriptor) -> String {
    format!(
        "{}@{}:{}",
        descriptor.identity.unique_id,
        descriptor.fingerprint.algorithm,
        descriptor.fingerprint.digest
    )
}

/// A new rack's route: the first stereo output pair no rack uses and the first unused mono
/// input, both within the selected devices' channel counts. Inputs may be shared once all are
/// in use; outputs never are. Without an input device the rack has no input (an instrument
/// rack).
///
/// # Errors
/// When the output device has no free stereo pair, so the rack would not be heard.
pub(super) fn new_rack_route(
    model: &Session,
    inputs: u16,
    outputs: u16,
) -> Result<RackChannelRoute, String> {
    let mut used_inputs = BTreeSet::new();
    let mut used_outputs = BTreeSet::new();
    for rack in &model.racks {
        let route = rack_route(model, rack);
        if let Some(input) = route.input {
            used_inputs.extend(channels(input));
        }
        used_outputs.extend(channels(route.output));
    }
    let outputs = u8::try_from(outputs.min(64)).unwrap_or(64);
    let inputs = u8::try_from(inputs.min(64)).unwrap_or(64);
    let left = (0..outputs.saturating_sub(1))
        .step_by(2)
        .find(|left| !used_outputs.contains(left) && !used_outputs.contains(&(left + 1)))
        .ok_or_else(|| match outputs {
            0 | 1 => "Choose an audio output device with a stereo pair before adding a rack"
                .to_owned(),
            _ => format!(
                "Every stereo pair of the {outputs}-channel output device is in use. Re-route a rack or choose a larger device."
            ),
        })?;
    let input = (inputs > 0).then(|| PhysicalChannels::Mono {
        channel: (0..inputs)
            .find(|channel| !used_inputs.contains(channel))
            .unwrap_or(0),
    });
    Ok(RackChannelRoute {
        input,
        output: PhysicalChannels::Stereo {
            left,
            right: left + 1,
        },
    })
}

fn channels(channels: PhysicalChannels) -> Vec<u8> {
    match channels {
        PhysicalChannels::Mono { channel } => vec![channel],
        PhysicalChannels::Stereo { left, right } => vec![left, right],
    }
}

/// A rack's hardware route, falling back to its source and endpoint layouts.
pub(super) fn rack_route(model: &Session, rack: &Rack) -> RackChannelRoute {
    model.rack_routes.get(&rack.id).copied().unwrap_or_else(|| {
        let default = |layout: Option<&ChannelLayout>| {
            if layout.is_some_and(|layout| layout.channels() == 1) {
                PhysicalChannels::Mono { channel: 0 }
            } else {
                PhysicalChannels::Stereo { left: 0, right: 1 }
            }
        };
        let source = model
            .sources
            .iter()
            .find(|source| source.id == rack.source_id)
            .map(|source| &source.layout);
        let endpoint = model
            .endpoints
            .iter()
            .find(|endpoint| endpoint.id == rack.endpoint_id)
            .map(|endpoint| &endpoint.layout);
        RackChannelRoute {
            input: Some(default(source)),
            output: default(endpoint),
        }
    })
}
