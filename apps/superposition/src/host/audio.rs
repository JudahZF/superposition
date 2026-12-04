//! Audio devices, engine start and stop, device-loss reconnect, and MIDI input.

use std::time::{Duration, Instant};

use sp_audio_io::{
    AudioDeviceId, AudioEndpoint, AudioEndpointEvent, AudioFormat, AudioRouteConfig,
};
use sp_midi::{
    MidiCcMonitor, MidiLearnController, MidiMappingTarget, MidirInput, map_controller_to_target,
};
use sp_model::{
    AudioDeviceSelection, AudioDeviceSettings, MAX_RACKS, MidiController, MidiMapping,
    MidiMappingId, NormalizedValue, ParameterAddress, ParameterId, PhysicalChannels,
    RackChannelRoute,
};

use super::Host;
use crate::{engine::PreparedAudio, platform_audio::PlatformAudioDevice};

/// Product buffer sizes, in frames.
pub(super) const BUFFER_CHOICES: [u32; 4] = [32, 64, 128, 256];
const RECONNECT_INTERVAL: Duration = Duration::from_secs(1);

impl Host {
    /// Starts audio on the selected route after an operator request. Cancels a pending
    /// reconnect.
    pub(super) fn start_engine(&mut self) -> Result<(), String> {
        self.reconnect_at = None;
        if self.online {
            return Ok(());
        }
        self.start_audio()
    }

    /// Stops audio and releases every live handle. Cancels a pending reconnect.
    pub(super) fn stop_engine(&mut self) -> Result<(), String> {
        self.reconnect_at = None;
        if self.audio.active_format().is_some() {
            self.audio
                .stop()
                .map_err(|error| format!("Audio engine did not stop cleanly: {error}"))?;
        }
        self.clear_live_handles();
        self.set_status("Audio engine stopped");
        Ok(())
    }

    /// Loads every unloaded rack, prepares the realtime graph and control queues, and starts the
    /// selected route.
    pub(super) fn start_audio(&mut self) -> Result<(), String> {
        self.validate_selected_audio_route()?;
        self.sync_worker_parameters()?;
        self.load_unloaded_racks()?;
        if self.controller.document().model.audio_settings.is_none() {
            self.persist_audio_settings();
        }
        let product = self.product.as_mut().map_err(|error| error.clone())?;
        let PreparedAudio {
            mut renderer,
            control,
            mapping_publisher,
            mappings,
        } = crate::engine::prepare_audio(product, &self.controller.document().model)?;
        let telemetry = renderer.telemetry();
        let mut midi_cc_monitor = None;
        if let Some(selected) = &self.selected_midi {
            let mut midi = MidirInput::new();
            midi.open_port(selected)
                .map_err(|error| format!("MIDI input could not open: {error}"))?;
            midi_cc_monitor = Some(midi.cc_monitor());
            renderer = renderer.with_midi_input(midi);
        }
        let mut route = self
            .selected_route
            .clone()
            .ok_or("Choose an audio output device before starting")?;
        route.format = AudioFormat::product(self.sample_rate_hz, self.buffer_frames)
            .map_err(|error| error.to_string())?;
        route.format.channel_count = self.device_channels(false);
        self.audio = crate::platform_audio::PlatformAudioEndpoint::with_renderer(renderer)
            .allow_device_reconfiguration();
        self.audio
            .start_route(route)
            .map_err(|error| format!("Audio could not start: {error}"))?;
        self.product_control = Some(control);
        self.midi_mapping_publisher = Some(mapping_publisher);
        self.midi_learn = MidiLearnController::from_table(mappings);
        self.midi_cc_monitor = midi_cc_monitor;
        self.telemetry = Some(telemetry);
        self.online = true;
        let racks = self.controller.document().model.racks.len();
        self.set_status(format!(
            "Audio engine online, {racks} {} loaded",
            if racks == 1 { "rack" } else { "racks" }
        ));
        Ok(())
    }

    /// Starts a worker for every rack with plug-ins that has none.
    fn load_unloaded_racks(&mut self) -> Result<(), String> {
        let racks = self.controller.document().model.racks.clone();
        for (rack_index, rack) in racks.iter().enumerate() {
            if rack.slots.is_empty()
                || self
                    .product
                    .as_ref()
                    .is_ok_and(|product| product.worker_running(rack_index))
            {
                continue;
            }
            let saved_states = self.saved_states(rack)?;
            self.product_mut()?
                .load_rack(rack_index, rack, &saved_states)
                .map_err(|error| format!("Rack {} could not load: {error}", rack_index + 1))?;
        }
        Ok(())
    }

    pub(super) fn clear_live_handles(&mut self) {
        if let Ok(product) = self.product.as_mut() {
            product.stop_retiring_workers();
        }
        self.online = false;
        self.product_control = None;
        self.pending_parameter_observations.clear();
        self.midi_mapping_publisher = None;
        self.midi_cc_monitor = None;
        self.telemetry = None;
        self.callback_load = None;
        self.cancel_midi_learn();
        self.last_rack_latency = [u32::MAX; MAX_RACKS];
    }

    /// Channel count of the selected input or output device, capped at 64.
    pub(super) fn device_channels(&self, input: bool) -> u16 {
        let route = self.selected_route.as_ref();
        let id = if input {
            route.and_then(|route| route.input.as_ref())
        } else {
            route.map(|route| &route.output)
        };
        id.and_then(|id| {
            self.audio_devices
                .iter()
                .find(|device| &device.info.id == id)
        })
        .map_or(0, |device| {
            if input {
                device.capabilities.max_input_channels.min(64)
            } else {
                device.capabilities.max_output_channels.min(64)
            }
        })
    }

    /// Whether a rack's route only uses channels the selected devices have.
    pub(super) fn route_fits(&self, route: RackChannelRoute) -> bool {
        physical_channels_fit(route.output, self.device_channels(false))
            && route
                .input
                .is_none_or(|input| physical_channels_fit(input, self.device_channels(true)))
    }

    fn validate_selected_audio_route(&self) -> Result<(), String> {
        let route = self
            .selected_route
            .as_ref()
            .ok_or("Choose an audio output device before starting")?;
        if self.device_channels(false) == 0 {
            return Err("Selected audio output is unavailable. Refresh devices.".to_owned());
        }
        if route.input.is_some() && self.device_channels(true) == 0 {
            return Err("Selected audio input is unavailable. Refresh devices.".to_owned());
        }
        if !available_buffer_frames(&self.audio_devices, route).contains(&self.buffer_frames) {
            return Err("Selected input and output do not share this buffer size".to_owned());
        }
        let session = &self.controller.document().model;
        for rack in &session.racks {
            if !self.route_fits(super::edit::rack_route(session, rack)) {
                return Err(format!(
                    "{} uses channels the selected devices do not have. Change its route.",
                    rack.name
                ));
            }
        }
        Ok(())
    }

    fn ensure_stopped(&self, action: &str) -> Result<(), String> {
        if self.online {
            Err(format!("Stop the engine to {action}"))
        } else {
            Ok(())
        }
    }

    pub(super) fn refresh_audio_devices(&mut self) -> Result<(), String> {
        self.ensure_stopped("refresh devices")?;
        self.audio_devices =
            route_devices().map_err(|error| format!("Audio device discovery failed: {error}"))?;
        if let Some(route) = &mut self.selected_route {
            if self
                .audio_devices
                .iter()
                .any(|device| device.info.id == route.output)
            {
                if route.input.as_ref().is_some_and(|input| {
                    !self
                        .audio_devices
                        .iter()
                        .any(|device| &device.info.id == input)
                }) {
                    route.input = None;
                }
                let buffers = available_buffer_frames(&self.audio_devices, route);
                if !buffers.contains(&self.buffer_frames) {
                    self.buffer_frames = buffers.first().copied().unwrap_or(128);
                }
            } else {
                self.selected_route = None;
            }
        }
        self.set_status("Audio device list refreshed");
        Ok(())
    }

    /// Selects the output device and, optionally, a separate or shared input device.
    pub(super) fn select_audio_devices(
        &mut self,
        output: &str,
        input: Option<&str>,
    ) -> Result<(), String> {
        self.ensure_stopped("change devices")?;
        let find = |id: &str, input: bool| {
            self.audio_devices
                .iter()
                .find(|device| {
                    device.info.id.as_str() == id
                        && if input {
                            device.capabilities.max_input_channels > 0
                        } else {
                            device.capabilities.max_output_channels > 0
                        }
                })
                .map(|device| device.info.id.clone())
                .ok_or_else(|| format!("`{id}` is not an available audio device"))
        };
        let route = AudioRouteConfig {
            output: find(output, false)?,
            input: input.map(|id| find(id, true)).transpose()?,
            format: AudioFormat::product(self.sample_rate_hz, self.buffer_frames)
                .map_err(|error| error.to_string())?,
        };
        let buffers = available_buffer_frames(&self.audio_devices, &route);
        if let Some(&first) = buffers.first()
            && !buffers.contains(&self.buffer_frames)
        {
            self.buffer_frames = first;
        }
        self.selected_route = Some(route);
        self.persist_audio_settings();
        Ok(())
    }

    pub(super) fn set_buffer_frames(&mut self, frames: u32) -> Result<(), String> {
        self.ensure_stopped("change the buffer size")?;
        let route = self
            .selected_route
            .as_ref()
            .ok_or("Choose an audio output device first")?;
        if !available_buffer_frames(&self.audio_devices, route).contains(&frames) {
            return Err(format!(
                "The selected devices do not support {frames} samples"
            ));
        }
        self.buffer_frames = frames;
        self.persist_audio_settings();
        Ok(())
    }

    /// Racks loaded from now on start at this rate; loaded ones restart when audio starts.
    pub(super) fn set_sample_rate(&mut self, sample_rate_hz: u32) -> Result<(), String> {
        self.ensure_stopped("change the sample rate")?;
        if !sp_audio_io::PRODUCT_SAMPLE_RATES_HZ.contains(&sample_rate_hz) {
            return Err(format!("{sample_rate_hz} Hz is not a product sample rate"));
        }
        self.sample_rate_hz = sample_rate_hz;
        self.product_mut()?.set_sample_rate(sample_rate_hz);
        self.persist_audio_settings();
        Ok(())
    }

    /// Writes the selected route, buffer size, and rate into the session.
    fn persist_audio_settings(&mut self) {
        let Some(route) = &self.selected_route else {
            return;
        };
        let selection = |id: &AudioDeviceId| {
            self.audio_devices
                .iter()
                .find(|device| &device.info.id == id)
                .map(|device| AudioDeviceSelection {
                    id: device.info.id.as_str().to_owned(),
                    name: device.info.name.clone(),
                })
        };
        let Some(output) = selection(&route.output) else {
            return;
        };
        let input = route.input.as_ref().and_then(selection);
        self.controller.document_mut().model.audio_settings = Some(AudioDeviceSettings {
            input,
            output,
            buffer_frames: self.buffer_frames,
            sample_rate_hz: self.sample_rate_hz,
        });
    }

    pub(super) fn poll_audio_event(&mut self) {
        let Some(event) = self.audio.poll_event() else {
            return;
        };
        let device = match event {
            AudioEndpointEvent::DeviceLost { device }
            | AudioEndpointEvent::DeviceConfigurationChanged { device } => device,
        };
        let _ = self.audio.stop();
        self.clear_live_handles();
        self.reconnect_at = Some(Instant::now() + RECONNECT_INTERVAL);
        self.show_fault(format!(
            "Audio device {device} changed or disconnected. The engine reconnects when it returns."
        ));
    }

    /// Restarts audio on the saved route once its devices are present again. A manual start or
    /// stop cancels the attempt.
    pub(super) fn poll_reconnect(&mut self, now: Instant) {
        let Some(due) = self.reconnect_at else {
            return;
        };
        if self.online {
            self.reconnect_at = None;
            return;
        }
        if now < due {
            return;
        }
        self.reconnect_at = Some(now + RECONNECT_INTERVAL);
        let Ok(devices) = route_devices() else {
            return;
        };
        let Some(route) = self
            .controller
            .document()
            .model
            .audio_settings
            .as_ref()
            .and_then(|settings| saved_route(&devices, settings))
        else {
            return;
        };
        self.audio_devices = devices;
        self.selected_route = Some(route);
        if self.validate_selected_audio_route().is_err() {
            return;
        }
        if self.start_audio().is_ok() {
            self.reconnect_at = None;
            self.fault = None;
            self.set_status("Audio device returned. The engine reconnected.");
        }
    }

    /// Sends each rack's changed plug-in latency to the engine's dry-delay compensation.
    pub(super) fn publish_latency_changes(&mut self) {
        if !self.online {
            return;
        }
        for rack in 0..MAX_RACKS {
            let Some(latency) = self
                .product
                .as_ref()
                .ok()
                .and_then(|product| product.rack_latency_samples(rack))
            else {
                continue;
            };
            if self.last_rack_latency[rack] != latency
                && self
                    .product_control
                    .as_mut()
                    .is_some_and(|control| control.set_rack_latency(rack, latency))
            {
                self.last_rack_latency[rack] = latency;
            }
        }
    }

    pub(super) fn sample_callback_load(&mut self, now: Instant) {
        let Some(telemetry) = &self.telemetry else {
            return;
        };
        if now.duration_since(self.load_sampled_at) >= super::LOAD_SAMPLE_INTERVAL {
            self.load_sampled_at = now;
            self.callback_load = Some(telemetry.take_callback_load().unwrap_or(0.0));
        }
    }

    /// Total deadline misses across racks, or `None` while offline.
    pub(super) fn deadline_misses(&self) -> Option<u64> {
        let telemetry = self.telemetry.as_ref()?;
        Some(
            (0..MAX_RACKS)
                .filter_map(|rack| telemetry.rack_diagnostics(rack))
                .map(|diagnostics| diagnostics.deadline_misses)
                .sum(),
        )
    }

    pub(super) fn refresh_midi_ports(&mut self) -> Result<(), String> {
        self.midi_ports = MidirInput::enumerate_ports()
            .map_err(|error| format!("MIDI discovery failed: {error}"))?;
        if self
            .selected_midi
            .as_ref()
            .is_some_and(|selected| !self.midi_ports.iter().any(|port| &port.id == selected))
        {
            self.selected_midi = self.midi_ports.first().map(|port| port.id.clone());
        }
        self.set_status("MIDI port list refreshed");
        Ok(())
    }

    /// Selects the MIDI input the engine opens at its next start, or none.
    pub(super) fn select_midi_port(&mut self, port: Option<&str>) -> Result<(), String> {
        self.selected_midi = port
            .map(|id| {
                self.midi_ports
                    .iter()
                    .find(|port| port.id.as_str() == id)
                    .map(|port| port.id.clone())
                    .ok_or_else(|| format!("`{id}` is not an available MIDI input"))
            })
            .transpose()?;
        self.set_status(if self.online {
            "MIDI input changes at the next engine start"
        } else {
            "MIDI input selected"
        });
        Ok(())
    }

    /// Arms MIDI Learn: the next CC maps to the parameter last touched in any plug-in editor.
    pub(super) fn arm_midi_learn(&mut self) -> Result<(), String> {
        if !self.online || self.midi_cc_monitor.is_none() {
            return Err("Start the engine with a MIDI input before arming MIDI Learn".to_owned());
        }
        self.midi_learn.cancel();
        self.midi_learn_target = None;
        self.midi_learn_armed = true;
        self.set_status("MIDI Learn armed. Touch a control in a plug-in editor, then move one CC.");
        Ok(())
    }

    pub(super) fn cancel_midi_learn(&mut self) {
        self.midi_learn.cancel();
        self.midi_learn_target = None;
        self.midi_learn_armed = false;
    }

    /// Applies the newest CC to its mapped parameter and completes an armed MIDI Learn.
    pub(super) fn poll_midi_learn(&mut self) {
        let Some(event) = self
            .midi_cc_monitor
            .as_mut()
            .and_then(MidiCcMonitor::take_latest)
        else {
            return;
        };
        let learned = self.midi_learn.observe(event);
        let table = learned.unwrap_or_else(|| self.midi_learn.table());
        let channel = (event.bytes[0] & 0x0f) + 1;
        let controller = event.bytes[1];
        if let Some(mapped) = table.target_for(channel, controller)
            && let Ok(value) =
                NormalizedValue::new(map_controller_to_target(event.bytes[2], mapped))
            && let Some(rack) = self
                .controller
                .document_mut()
                .model
                .racks
                .get_mut(mapped.rack_index)
        {
            if let Some(slot) = rack.slots.get_mut(mapped.slot_index) {
                slot.parameters
                    .values
                    .insert(ParameterId(mapped.parameter_id.to_string()), value);
            }
            let snapshot = rack.clone();
            if let Ok(product) = self.product.as_mut() {
                product.update_rack_snapshot(mapped.rack_index, &snapshot);
            }
        }
        if learned.is_none() {
            return;
        }
        let Some(target) = self.midi_learn_target.take() else {
            return;
        };
        self.midi_learn_armed = false;
        match self.learned_mapping(target, channel, controller) {
            Some((mapping, described)) => {
                let model = &mut self.controller.document_mut().model;
                model.midi_mappings.retain(|existing| {
                    existing.source.channel != channel || existing.source.controller != controller
                });
                model.midi_mappings.push(mapping);
                if self
                    .midi_mapping_publisher
                    .as_mut()
                    .is_some_and(|publisher| publisher.publish(table).is_ok())
                {
                    self.set_status(format!("Mapped CC {controller} to {described}"));
                } else {
                    self.show_fault(
                        "The MIDI mapping queue is full. Restart the engine to apply the mapping.",
                    );
                }
            }
            None => self.show_fault("The MIDI Learn target is no longer in the session"),
        }
    }

    /// The session mapping for a learned target, with its `Rack, Plug-in, Parameter` label.
    fn learned_mapping(
        &self,
        target: MidiMappingTarget,
        channel: u8,
        controller: u8,
    ) -> Option<(MidiMapping, String)> {
        let rack = self
            .controller
            .document()
            .model
            .racks
            .get(target.rack_index)?;
        let slot = rack.slots.get(target.slot_index)?;
        let parameter_id = ParameterId(target.parameter_id.to_string());
        let described = self.parameter_label(rack, slot, &parameter_id);
        let mapping = MidiMapping {
            id: MidiMappingId(format!("midi-{channel}-{controller}")),
            source: MidiController {
                channel,
                controller,
            },
            target: ParameterAddress {
                rack_id: rack.id.clone(),
                slot_id: slot.id.clone(),
                parameter_id,
            },
            minimum: NormalizedValue::new(target.minimum).ok()?,
            maximum: NormalizedValue::new(target.maximum).ok()?,
        };
        Some((mapping, described))
    }

    /// Removes one MIDI mapping and republishes the table.
    pub(super) fn remove_midi_mapping(&mut self, mapping_id: &str) -> Result<(), String> {
        let model = &mut self.controller.document_mut().model;
        let index = model
            .midi_mappings
            .iter()
            .position(|mapping| mapping.id.0 == mapping_id)
            .ok_or_else(|| format!("MIDI mapping `{mapping_id}` does not exist"))?;
        model.midi_mappings.remove(index);
        let table = sp_audio_io::product_midi_mappings(&self.controller.document().model);
        self.midi_learn = MidiLearnController::from_table(table);
        if let Some(publisher) = self.midi_mapping_publisher.as_mut()
            && publisher.publish(table).is_err()
        {
            let message = "The MIDI mapping queue is full. Restart the engine to apply the change.";
            self.show_fault(message);
            return Err(message.to_owned());
        }
        self.set_status("MIDI mapping removed");
        Ok(())
    }

    /// `Rack, Plug-in, Parameter` for a parameter address.
    pub(super) fn parameter_label(
        &self,
        rack: &sp_model::Rack,
        slot: &sp_model::PluginSlot,
        parameter: &ParameterId,
    ) -> String {
        let name = self
            .product
            .as_ref()
            .ok()
            .and_then(|product| {
                product
                    .scene_parameter_metadata(slot)
                    .iter()
                    .find(|metadata| metadata.id.to_string() == parameter.0)
                    .map(|metadata| metadata.name.clone())
            })
            .unwrap_or_else(|| format!("Parameter {}", parameter.0));
        format!("{}, {}, {name}", rack.name, slot.plugin.identity.name)
    }

    /// The pending MIDI Learn target, once a control was touched.
    pub(super) fn midi_learn_label(&self) -> Option<String> {
        let target = self.midi_learn_target?;
        let rack = self
            .controller
            .document()
            .model
            .racks
            .get(target.rack_index)?;
        let slot = rack.slots.get(target.slot_index)?;
        Some(self.parameter_label(rack, slot, &ParameterId(target.parameter_id.to_string())))
    }
}

/// Devices that can carry a product route.
pub(super) fn route_devices()
-> Result<Vec<PlatformAudioDevice>, Box<dyn std::error::Error + Send + Sync>> {
    Ok(crate::platform_audio::enumerate_devices()?
        .into_iter()
        .filter(|device| {
            (device.capabilities.max_input_channels > 0
                || device.capabilities.max_output_channels > 0)
                && !device.supported_buffer_frames.is_empty()
        })
        .collect())
}

/// The saved route, matched by device ID and name, or by a unique name when a device returns
/// with a new ID.
pub(super) fn saved_route(
    devices: &[PlatformAudioDevice],
    settings: &AudioDeviceSettings,
) -> Option<AudioRouteConfig> {
    let output = resolve_audio_device(devices, &settings.output, false)?;
    let input = match &settings.input {
        Some(selection) => Some(resolve_audio_device(devices, selection, true)?),
        None => None,
    };
    Some(AudioRouteConfig {
        input,
        output,
        format: AudioFormat::product(settings.sample_rate_hz, settings.buffer_frames).ok()?,
    })
}

/// A session without saved audio settings starts on the system's default devices, so racks can
/// be added before the operator opens Setup. Nothing is written to the session until audio
/// starts or a device is chosen.
pub(super) fn default_route(devices: &[PlatformAudioDevice]) -> Option<AudioRouteConfig> {
    let pick = |input: bool| {
        let usable = devices.iter().filter(move |device| {
            if input {
                device.capabilities.max_input_channels > 0
            } else {
                device.capabilities.max_output_channels > 0
            }
        });
        usable
            .clone()
            .find(|device| {
                if input {
                    device.capabilities.is_default_input
                } else {
                    device.capabilities.is_default_output
                }
            })
            .or_else(|| usable.clone().next())
            .map(|device| device.info.id.clone())
    };
    Some(AudioRouteConfig {
        output: pick(false)?,
        input: pick(true),
        format: AudioFormat::product(sp_audio_io::PRODUCT_SAMPLE_RATE_HZ, 128).ok()?,
    })
}

fn resolve_audio_device(
    devices: &[PlatformAudioDevice],
    saved: &AudioDeviceSelection,
    input: bool,
) -> Option<AudioDeviceId> {
    let candidates = devices.iter().filter(|device| {
        if input {
            device.capabilities.max_input_channels > 0
        } else {
            device.capabilities.max_output_channels > 0
        }
    });
    if let Some(device) = candidates
        .clone()
        .find(|device| device.info.id.as_str() == saved.id && device.info.name == saved.name)
    {
        return Some(device.info.id.clone());
    }
    let mut matching_names = candidates.filter(|device| device.info.name == saved.name);
    let device = matching_names.next()?;
    matching_names
        .next()
        .is_none()
        .then(|| device.info.id.clone())
}

/// Buffer sizes both devices of a route support.
pub(super) fn available_buffer_frames(
    devices: &[PlatformAudioDevice],
    route: &AudioRouteConfig,
) -> Vec<u32> {
    let Some(output) = devices.iter().find(|device| device.info.id == route.output) else {
        return Vec::new();
    };
    output
        .supported_buffer_frames
        .iter()
        .copied()
        .filter(|frames| {
            BUFFER_CHOICES.contains(frames)
                && route.input.as_ref().is_none_or(|input| {
                    devices
                        .iter()
                        .find(|device| &device.info.id == input)
                        .is_some_and(|device| device.supported_buffer_frames.contains(frames))
                })
        })
        .collect()
}

pub(super) fn physical_channels_fit(route: PhysicalChannels, channel_count: u16) -> bool {
    match route {
        PhysicalChannels::Mono { channel } => u16::from(channel) < channel_count,
        PhysicalChannels::Stereo { left, right } => {
            left != right && u16::from(left) < channel_count && u16::from(right) < channel_count
        }
    }
}
