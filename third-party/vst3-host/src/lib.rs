//! # vst3-host
//!
//! A safe, simple, and lightweight Rust library for hosting VST3 plugins with MIDI and
//! advanced plugin compatibility features.
//!
//! The audio path is correctness-first, not yet lock-free/real-time-tuned — see the
//! [audio processing](https://docs.rs/vst3-host) notes for the current model and limits.
//!
//! ## Usage
//!
//! ```no_run
//! use vst3_host::prelude::*;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! // Create a host with custom settings
//! let mut host = Vst3Host::builder()
//!     .sample_rate(48000.0)
//!     .block_size(256)
//!     .add_scan_path("./my-plugins")
//!     .build()?;
//!
//! // Load and configure plugin
//! let mut plugin = host.load_plugin("/path/to/plugin.vst3")?;
//! plugin.start_processing()?;
//!
//! // Real-time parameter automation
//! plugin.update_parameters(|update| {
//!     update.set(1, 0.5).set(2, 0.8);
//!     Ok(())
//! })?;
//! # Ok(())
//! # }
//! ```

#![deny(missing_docs)]

pub mod audio;
pub mod error;
pub mod host;
pub mod midi;
pub mod parameters;
pub mod plugin;

pub mod discovery;

mod internal;

pub use audio::{
    AudioBuffers, AudioBusBuffer, AudioBusConfig, AudioBusLayout, AudioConfig, AudioLevels,
    BusArrangements, BusAudioBuffers, BusDirection, ChannelLevel, MediaType, SpeakerArrangement,
};
pub use discovery::{
    get_detailed_plugin_info, BusInfo, BusLayout, ClassInfo, DetailedPluginInfo, FactoryInfo,
    PluginReport,
};
pub use error::{Error, Result};
pub use host::{DiscoveryProgress, Vst3Host, Vst3HostBuilder};
pub use midi::{
    cc, MidiChannel, MidiEvent, NoteExpressionInfo, NoteExpressionType, NoteId, OutputEvent,
    PluginEvent, PluginEventData,
};
pub use parameters::{
    AutomationCurve, AutomationPoint, Parameter, ParameterAutomation, ParameterChange,
};
pub use plugin::{
    AutomationState, ContextMenuItem, DataExchangeBlock, HostNotification, MainThreadEditorHandle,
    MainThreadService, MainThreadServiceStats, OutputMidiConsumer, ParameterEdit,
    ParameterEditKind, Plugin, PluginInfo, PluginPreset, PluginUnit, ProcessMode, ProgramPitchName,
    ProgressKind, ProgressValue, RestartFlags, StateContext, WindowHandle,
};

/// Prelude module for convenient imports
pub mod prelude {
    pub use crate::{
        audio::{
            AudioBuffers, AudioBusBuffer, AudioBusConfig, AudioBusLayout, AudioConfig, AudioLevels,
            BusArrangements, BusAudioBuffers, BusDirection, ChannelLevel, MediaType,
            SpeakerArrangement,
        },
        // NOTE: `Result` is intentionally NOT re-exported here. A single-type-param
        // `Result<T>` alias in a glob prelude shadows `std::result::Result` and breaks
        // any `Result<T, E>` written by consumers. Use `vst3_host::Result` explicitly.
        error::Error,
        host::{DiscoveryProgress, Vst3Host, Vst3HostBuilder},
        midi::{
            cc, MidiChannel, MidiEvent, NoteExpressionInfo, NoteExpressionType, NoteId,
            OutputEvent, PluginEvent, PluginEventData,
        },
        parameters::{AutomationCurve, AutomationPoint, Parameter, ParameterAutomation},
        plugin::{
            AutomationState, ContextMenuItem, DataExchangeBlock, HostNotification,
            OutputEventConsumer, OutputMidiConsumer, ParameterEdit, ParameterEditKind, Plugin,
            PluginInfo, ProcessMode, ProgramPitchName, ProgressKind, ProgressValue, StateContext,
            WindowHandle,
        },
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_host_creation() {
        let host = Vst3Host::new();
        assert!(host.is_ok());
    }

    #[test]
    fn new_scans_default_paths_like_default() {
        // new() and Vst3Host::default() must agree on scan_default_paths (both scan).
        let via_new = Vst3Host::new().unwrap();
        assert!(
            via_new.scan_default_paths,
            "Vst3Host::new() should scan standard system paths"
        );
        assert_eq!(
            via_new.scan_default_paths,
            Vst3Host::default().scan_default_paths
        );
    }

    #[test]
    fn test_host_builder() {
        let host = Vst3Host::builder()
            .sample_rate(48000.0)
            .block_size(1024)
            .build();
        assert!(host.is_ok());

        let host = host.unwrap();
        assert_eq!(host.config().sample_rate, 48000.0);
        assert_eq!(host.config().block_size, 1024);
    }
}
