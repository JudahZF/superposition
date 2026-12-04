use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sp_audio_io::{
    AudioDeviceCapabilities, AudioDeviceId, AudioDeviceInfo, AudioFormat, AudioRouteConfig,
    ProductControl,
};
use sp_model::{
    MAX_SCENE_PARAMETER_VALUES, NormalizedParameters, NormalizedValue, ParameterId,
    PhysicalChannels, PluginDescriptor, PluginFingerprint, PluginIdentity, PluginInstanceId,
    PluginSlot, Session,
};
use sp_session::SessionController;

use super::{
    AUTOSAVE_INTERVAL, Host, audio,
    edit::{build_id_of, new_rack_route},
    matching_slot,
    scenes::{parameter_choices, snapshot_scene},
};
use crate::{CatalogPlugin, MirroredParameterUpdate, platform_audio::PlatformAudioDevice};

fn unique_root(label: &str) -> std::path::PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "superposition-host-{label}-{}-{unique}",
        std::process::id()
    ))
}

fn device(id: &str, name: &str, inputs: u16, outputs: u16) -> PlatformAudioDevice {
    PlatformAudioDevice {
        info: AudioDeviceInfo {
            id: AudioDeviceId::new(id),
            name: name.to_owned(),
            max_output_channels: outputs,
        },
        capabilities: AudioDeviceCapabilities {
            max_input_channels: inputs,
            max_output_channels: outputs,
            is_default_input: false,
            is_default_output: false,
        },
        supported_buffer_frames: vec![128],
    }
}

/// A host without plug-in helpers, on one fake interface with `inputs` and `outputs`.
fn host_with_device(label: &str, inputs: u16, outputs: u16) -> Host {
    let mut host = Host::new(
        SessionController::empty(unique_root(label)),
        Err("helpers unavailable in host test".to_owned()),
    );
    host.audio_devices = vec![device("test:interface", "Interface", inputs, outputs)];
    host.selected_route = Some(AudioRouteConfig {
        input: (inputs > 0).then(|| AudioDeviceId::new("test:interface")),
        output: AudioDeviceId::new("test:interface"),
        format: AudioFormat::product(48_000, 128).expect("product format"),
    });
    host
}

fn host(label: &str) -> Host {
    host_with_device(label, 8, 16)
}

fn descriptor(class_id: &str, digest: &str) -> PluginDescriptor {
    PluginDescriptor {
        identity: PluginIdentity {
            vendor: "test".to_owned(),
            name: class_id.to_owned(),
            unique_id: class_id.to_owned(),
        },
        fingerprint: PluginFingerprint {
            algorithm: "sha256".to_owned(),
            digest: digest.to_owned(),
            plugin_version: "1".to_owned(),
        },
    }
}

fn plugin_slot(id: &str, name: &str, parameters: usize) -> PluginSlot {
    PluginSlot {
        id: PluginInstanceId(id.to_owned()),
        plugin: descriptor(name, "test"),
        bypassed: false,
        sidechain: None,
        parameters: NormalizedParameters {
            values: (0..parameters)
                .map(|index| (ParameterId(index.to_string()), NormalizedValue(0.5)))
                .collect(),
        },
    }
}

fn large_plugin_scene_host() -> Host {
    let mut host = host("scene");
    host.add_rack(None).expect("rack fits the device");
    host.controller.document_mut().model.racks[0]
        .slots
        .push(plugin_slot("test-slot", "test", 713));
    host
}

#[test]
fn new_rack_routes_take_free_channels_of_the_selected_devices() {
    let mut session = Session::new();
    let mut routes = Vec::new();
    for index in 0..2 {
        let route = new_rack_route(&session, 1, 4).expect("a free stereo pair");
        let rack = sp_model::RackId(format!("rack-{index}"));
        session.rack_routes.insert(rack.clone(), route);
        session.racks.push(sp_model::Rack {
            id: rack,
            name: String::new(),
            source_id: sp_model::SourceId("in".to_owned()),
            endpoint_id: sp_model::EndpointId("out".to_owned()),
            topology: sp_model::RackTopology::Serial,
            gain_db: sp_model::GainDb::default(),
            muted: false,
            bypassed: false,
            slots: Vec::new(),
        });
        routes.push(route);
    }
    assert_eq!(
        routes[0].output,
        PhysicalChannels::Stereo { left: 0, right: 1 }
    );
    assert_eq!(
        routes[1].output,
        PhysicalChannels::Stereo { left: 2, right: 3 }
    );
    assert_eq!(
        routes[1].input,
        Some(PhysicalChannels::Mono { channel: 0 }),
        "a one-input device shares its input once every input is used"
    );
    assert!(
        new_rack_route(&session, 1, 4).is_err(),
        "a four-channel output has two stereo pairs"
    );
    assert!(
        new_rack_route(&Session::new(), 2, 1).is_err(),
        "mono output"
    );
    assert_eq!(
        new_rack_route(&Session::new(), 0, 2)
            .expect("output-only device")
            .input,
        None,
        "without an input device the rack has no input"
    );
}

#[test]
fn rack_add_without_a_free_output_pair_changes_nothing() {
    let mut host = host_with_device("rack-route", 2, 2);
    host.add_rack(None).expect("first rack fits");
    let before = host.controller.document().model.clone();

    let error = host.add_rack(None).expect_err("no second stereo pair");

    assert!(error.contains("in use"), "{error}");
    assert_eq!(host.controller.document().model, before);
    let model = &host.controller.document().model;
    assert_eq!(model.racks[0].source_id.0, "input-1");
    assert!(
        model.rack_routes[&model.racks[0].id].input.is_some(),
        "a rack on a device with inputs gets an input"
    );
    model.validate().expect("rack routes are valid");
}

/// A native and a Windows build of one VST3 class are distinct catalog entries; a slot picks
/// its build by ID and reports the platform of its own fingerprint.
#[test]
fn catalog_build_ids_keep_native_and_windows_builds_apart() {
    let mut host = host("build-id");
    let native = descriptor("acme-eq", "native-digest");
    let windows = descriptor("acme-eq", "windows-digest");
    assert_ne!(build_id_of(&native), build_id_of(&windows));
    host.catalog = [(&native, false), (&windows, true)]
        .into_iter()
        .map(|(descriptor, windows)| CatalogPlugin {
            descriptor: descriptor.clone(),
            parameters: NormalizedParameters::default(),
            sidechain_capable: false,
            windows,
        })
        .collect();
    let rack = host.add_rack(None).expect("rack fits");

    // Without plug-in helpers the rack cannot load, but the slot is in the session.
    let _ = host.add_plugin(&rack.0, &build_id_of(&windows));

    let snapshot = host.call("snapshot", Value::Null).expect("snapshot");
    let slot = &snapshot["racks"][0]["slots"][0];
    assert_eq!(slot["buildId"], build_id_of(&windows));
    assert_eq!(slot["platform"], "windows");
    let catalog = snapshot["plugins"]["catalog"]
        .as_array()
        .expect("catalog list");
    assert_eq!(catalog.len(), 2);
    assert_ne!(catalog[0]["buildId"], catalog[1]["buildId"]);
    assert!(
        host.add_plugin(&rack.0, "acme-eq").is_err(),
        "a class ID alone is not a build"
    );
}

#[test]
fn calls_bump_the_revision_and_reject_bad_requests() {
    let mut host = host("api");
    let revision =
        |host: &mut Host| host.call("meters", Value::Null).expect("meters")["revision"].clone();
    let start = revision(&mut host);
    host.call("snapshot", Value::Null).expect("snapshot");
    assert_eq!(revision(&mut host), start, "reads do not move the revision");

    let added = host.call("rack.add", json!({})).expect("rack.add");
    let rack_id = added["rackId"].as_str().expect("new rack ID").to_owned();
    assert_ne!(revision(&mut host), start);
    host.call(
        "rack.setControls",
        json!({ "rackId": rack_id, "gainDb": -6.0, "muted": true }),
    )
    .expect("offline controls change the session");
    let snapshot = host.call("snapshot", Value::Null).expect("snapshot");
    assert_eq!(snapshot["racks"][0]["gainDb"], -6.0);
    assert_eq!(snapshot["racks"][0]["muted"], true);
    assert_eq!(snapshot["racks"][0]["bypassed"], false);
    assert_eq!(snapshot["session"]["dirty"], true);

    assert!(host.call("rack.explode", Value::Null).is_err());
    assert!(
        host.call("rack.rename", json!({ "rackId": rack_id }))
            .is_err()
    );
    assert!(
        host.call(
            "rack.rename",
            json!({ "rackId": rack_id, "name": "Vox", "extra": 1 })
        )
        .is_err()
    );
}

#[test]
fn hot_plugins_follow_slot_and_rack_removal() {
    let mut host = host("hot-plugins");
    let racks = [
        host.add_rack(None).expect("rack 1"),
        host.add_rack(None).expect("rack 2"),
    ];
    for rack in 0..2 {
        for slot in 0..2 {
            host.controller.document_mut().model.racks[rack]
                .slots
                .push(plugin_slot(&format!("slot{slot}"), "test", 1));
        }
    }
    let pin = |host: &mut Host, rack: usize, slot: &str, pinned: bool| {
        host.set_hot_plugin(&racks[rack].0, slot, pinned)
            .expect("slot exists");
    };
    pin(&mut host, 0, "slot1", true);
    pin(&mut host, 1, "slot0", true);
    pin(&mut host, 0, "slot0", true);
    pin(&mut host, 0, "slot1", false);
    let pins = |host: &Host| {
        host.controller
            .document()
            .model
            .hot_plugins
            .iter()
            .map(|pin| (pin.rack_id.0.clone(), pin.slot_id.0.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        pins(&host),
        [
            ("rack-2".to_owned(), "slot0".to_owned()),
            ("rack-1".to_owned(), "slot0".to_owned())
        ]
    );

    let _ = host.remove_slot(&racks[0].0, "slot0");
    assert_eq!(pins(&host), [("rack-2".to_owned(), "slot0".to_owned())]);
    let _ = host.remove_rack(&racks[1].0);
    assert!(pins(&host).is_empty());
    host.controller
        .document()
        .model
        .validate()
        .expect("hot plug-ins stay valid");
}

/// Racks join and leave pages, and removed racks leave every page.
#[test]
fn pages_follow_rack_edits() {
    let mut host = host("pages");
    let racks: Vec<_> = (0..4)
        .map(|_| host.add_rack(None).expect("rack fits"))
        .collect();
    let page = host
        .add_page(None, &[racks[0].0.clone()])
        .expect("page fits");
    host.set_page_rack(&page.0, &racks[3].0, true)
        .expect("rack and page exist");
    host.move_rack(&racks[3].0, 0).expect("rack exists");
    let ids: Vec<String> = host
        .controller
        .document()
        .model
        .racks
        .iter()
        .map(|rack| rack.id.0.clone())
        .collect();
    assert_eq!(ids, ["rack-4", "rack-1", "rack-2", "rack-3"]);

    let added = host.add_rack(Some(&page.0)).expect("rack fits");
    let model = &host.controller.document().model;
    assert_eq!(
        model.pages[0].racks,
        [racks[0].clone(), racks[3].clone(), added]
    );
    assert_eq!(model.pages[0].name, "Page 1");

    host.remove_rack(&racks[3].0).expect("rack exists");
    let model = &host.controller.document().model;
    assert!(model.pages[0].racks.iter().all(|id| *id != racks[3]));
    model.validate().expect("pages drop removed racks");
}

#[test]
fn stale_parameter_feedback_does_not_match_replaced_slot_identity() {
    let mut host = large_plugin_scene_host();
    let model = &host.controller.document().model;
    let slot = &model.racks[0].slots[0];
    let update = MirroredParameterUpdate {
        rack_index: 0,
        slot_index: 0,
        rack_id: model.racks[0].id.clone(),
        slot_id: slot.id.clone(),
        fingerprint: slot.plugin.fingerprint.digest.clone(),
        class_id: slot.plugin.identity.unique_id.clone(),
        bank_generation: 2,
        parameter_id: 7,
        value: NormalizedValue(0.8),
    };
    assert!(matching_slot(model, &update).is_some());
    host.controller.document_mut().model.racks[0].slots[0].id =
        PluginInstanceId("replacement".to_owned());
    assert!(matching_slot(&host.controller.document().model, &update).is_none());
}

#[test]
fn stale_native_observation_does_not_follow_a_newer_host_value() {
    let mut host = large_plugin_scene_host();
    let (control, _receiver) = ProductControl::new();
    host.product_control = Some(control);
    host.pending_parameter_observations.insert((0, 0, 7), 0.2);
    // The model's 0.5 is newer than this unsent observation.
    host.flush_parameter_observations();
    assert!(host.pending_parameter_observations.is_empty());
}

#[test]
fn scene_capture_and_update_keep_sparse_scope_for_large_plugins() {
    let mut host = large_plugin_scene_host();
    let before = host.controller.document().model.clone();
    let rack_id = before.racks[0].id.clone();
    let slot_id = before.racks[0].slots[0].id.clone();
    let scope = vec![sp_model::SceneParameterValue {
        rack_id: rack_id.clone(),
        slot_id: slot_id.clone(),
        parameter_id: ParameterId("712".to_owned()),
        value: NormalizedValue(0.0),
        transition: sp_model::SceneParameterTransition::Ramp,
    }];

    let error = host
        .call(
            "scene.capture",
            json!({ "parameters": [{ "rackId": rack_id.0, "slotId": slot_id.0, "parameterId": "712" }] }),
        )
        .expect_err("parameter capture needs workers");
    assert!(error.contains("workers are unavailable"), "{error}");
    assert_eq!(host.controller.document().model, before);

    let captured = snapshot_scene(
        &before,
        sp_model::SceneId("scene-1".to_owned()),
        "Scene 1".to_owned(),
        250,
        None,
        &scope,
    )
    .expect("sparse model snapshot");
    host.controller.document_mut().model.scenes.push(captured);
    let model = &host.controller.document().model;
    assert_eq!(model.racks[0].slots[0].parameters.values.len(), 713);
    assert_eq!(model.scenes[0].parameter_values.len(), 1);
    assert_eq!(
        model.scenes[0].parameter_values[0].value,
        NormalizedValue(0.5)
    );
    assert_eq!(model.scenes[0].rack_bypasses.len(), 1);

    host.controller.document_mut().model.racks[0].slots[0]
        .parameters
        .values
        .insert(ParameterId("712".to_owned()), NormalizedValue(0.8));
    let model = &host.controller.document().model;
    let scene = &model.scenes[0];
    let updated = snapshot_scene(
        model,
        scene.id.clone(),
        scene.name.clone(),
        scene.transition_ms,
        None,
        &scene.parameter_values,
    )
    .expect("update keeps existing scope");
    assert_eq!(updated.parameter_values.len(), 1);
    assert_eq!(updated.parameter_values[0].parameter_id.0, "712");
    assert_eq!(updated.parameter_values[0].value, NormalizedValue(0.8));

    let too_many = vec![updated.parameter_values[0].clone(); MAX_SCENE_PARAMETER_VALUES + 1];
    let error = snapshot_scene(model, updated.id, updated.name, 0, None, &too_many)
        .expect_err("scope over the limit");
    assert!(error.contains("maximum is 256"), "{error}");

    host.controller
        .document_mut()
        .model
        .midi_mappings
        .push(sp_model::MidiMapping {
            id: sp_model::MidiMappingId("test-midi".to_owned()),
            source: sp_model::MidiController {
                channel: 1,
                controller: 1,
            },
            target: sp_model::ParameterAddress {
                rack_id: rack_id.clone(),
                slot_id: slot_id.clone(),
                parameter_id: ParameterId("712".to_owned()),
            },
            minimum: NormalizedValue(0.0),
            maximum: NormalizedValue(1.0),
        });
    let _ = host.remove_slot(&rack_id.0, &slot_id.0);
    let model = &host.controller.document().model;
    model
        .validate()
        .expect("slot removal cleans scene and MIDI references");
    assert!(model.scenes[0].parameter_values.is_empty());
    assert!(model.scenes[0].bypasses.is_empty());
    assert!(model.midi_mappings.is_empty());
    let _ = host.remove_rack(&rack_id.0);
    let model = &host.controller.document().model;
    model
        .validate()
        .expect("rack removal cleans scene and route references");
    assert!(model.scenes[0].rack_bypasses.is_empty());
}

/// A scene recalls the controls of only the racks it includes.
#[test]
fn scenes_capture_only_their_included_racks() {
    let mut host = host("scene-racks");
    let first = host.add_rack(None).expect("rack 1");
    host.add_rack(None).expect("rack 2");
    let created = host
        .call(
            "scene.capture",
            json!({ "name": "Verse", "rackIds": [first.0.clone()], "transitionMs": 500 }),
        )
        .expect("capture without parameters needs no workers");
    let scene_id = created["sceneId"].as_str().expect("scene ID").to_owned();
    let snapshot = host.call("snapshot", Value::Null).expect("snapshot");
    let scene = &snapshot["scenes"][0];
    assert_eq!(scene["rackIds"], json!([first.0]));
    assert_eq!(scene["transitionMs"], 500);
    assert_eq!(snapshot["activeSceneId"], scene_id);

    host.call(
        "scene.edit",
        json!({ "sceneId": scene_id, "name": "Chorus" }),
    )
    .expect("rename in place");
    let model = &host.controller.document().model;
    assert_eq!(model.scenes[0].name, "Chorus");
    assert_eq!(
        model.scenes[0].gains.len(),
        1,
        "a rename keeps the rack scope"
    );
    assert!(
        host.call(
            "scene.edit",
            json!({ "sceneId": scene_id, "transitionMs": 60_000 })
        )
        .is_err()
    );
}

/// A new capture preselects the first two automatable parameters of every plug-in.
#[test]
fn scene_capture_defaults_to_two_parameters_per_plugin() {
    let mut host = host("scene-defaults");
    host.add_rack(None).expect("rack fits");
    host.controller.document_mut().model.racks[0]
        .slots
        .push(plugin_slot("defaults-slot", "test", 5));
    let metadata: Vec<sp_model::PluginParameterMetadata> = (0..5)
        .map(|id| sp_model::PluginParameterMetadata {
            id,
            name: format!("Parameter {id}"),
            short_name: String::new(),
            unit: String::new(),
            default_normalized: None,
            step_count: 0,
            automatable: id != 0,
            read_only: false,
            bypass: false,
        })
        .collect();
    let choices = parameter_choices(&host.controller.document().model, None, |_| &metadata);
    let ids: Vec<&str> = choices
        .iter()
        .filter(|choice| choice.selected)
        .map(|choice| choice.parameter_id.as_str())
        .collect();
    assert_eq!(ids, ["1", "2"], "the first two automatable parameters");
}

#[test]
fn dirty_session_autosaves_on_deadline_and_reschedules() {
    let mut host = host("autosave");
    host.add_rack(None).expect("rack fits");
    assert!(host.controller.is_dirty());
    let now = Instant::now();
    host.next_autosave_at = now
        .checked_sub(Duration::from_secs(1))
        .expect("past instant");

    host.autosave_if_due(now);

    assert!(!host.controller.is_dirty());
    assert!(host.next_autosave_at >= now + AUTOSAVE_INTERVAL);
}

#[test]
fn full_live_queue_does_not_commit_rack_controls_to_session() {
    let mut host = host("rack-controls");
    let rack = host.add_rack(None).expect("rack fits");
    let before = host.controller.document().model.clone();
    let (mut control, _receiver) = ProductControl::new();
    while control.trigger_scene(usize::MAX) {}
    host.product_control = Some(control);
    host.online = true;

    let error = host
        .set_rack_controls(&rack.0, -12.0, true, true)
        .expect_err("queue is full");

    assert!(error.contains("queue is full"), "{error}");
    assert_eq!(host.controller.document().model, before);
}

/// A reconnected device often returns with a new `CoreAudio` ID; the name must still match.
#[test]
fn saved_route_finds_a_returned_device_by_name() {
    use sp_model::{AudioDeviceSelection, AudioDeviceSettings};

    let selection = AudioDeviceSelection {
        id: "coreaudio:10".to_owned(),
        name: "Stage Interface".to_owned(),
    };
    let settings = AudioDeviceSettings {
        input: Some(selection.clone()),
        output: selection,
        buffer_frames: 128,
        sample_rate_hz: 48_000,
    };

    assert!(
        audio::saved_route(&[], &settings).is_none(),
        "missing device waits"
    );
    let returned = [device("coreaudio:42", "Stage Interface", 2, 2)];
    let route = audio::saved_route(&returned, &settings).expect("device returned");
    assert_eq!(route.output.as_str(), "coreaudio:42");
    assert_eq!(
        route.input.as_ref().map(AudioDeviceId::as_str),
        Some("coreaudio:42")
    );
    assert_eq!(route.format.max_frames_per_callback, 128);
}

#[test]
fn reconnect_waits_for_its_interval_and_yields_to_manual_control() {
    let mut host = large_plugin_scene_host();
    let now = Instant::now();

    // Not due yet: nothing changes.
    host.reconnect_at = Some(now + Duration::from_secs(1));
    host.poll_reconnect(now);
    assert_eq!(host.reconnect_at, Some(now + Duration::from_secs(1)));
    assert!(!host.online);

    // Due, but the session has no saved route: stay offline and retry later.
    host.poll_reconnect(now + Duration::from_secs(1));
    assert!(!host.online);
    assert!(
        host.reconnect_at
            .is_some_and(|due| due > now + Duration::from_secs(1))
    );

    // A manual start already brought audio back: the automatic attempt ends.
    host.online = true;
    host.poll_reconnect(now + Duration::from_secs(5));
    assert_eq!(host.reconnect_at, None);
}
