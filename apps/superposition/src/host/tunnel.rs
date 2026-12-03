//! Linux: the Tunnel network-audio device.
//!
//! Starting the device makes `tunnel:<name>` an audio device; routing to and from Lambda is done
//! on the Tunnel master. The device runs until stopped, because adoption and PTP lock take
//! seconds. Settings persist in `<app support>/tunnel.json`.

use std::{net::Ipv4Addr, path::PathBuf, sync::Arc};

use serde::{Deserialize, Serialize};
use sp_audio_io::BlockFrames;
use sp_audio_io_tunnel::{
    AddedLatency, Interface, Interfaces, TunnelChannels, TunnelConfig, TunnelDevice,
};

use super::Host;
use crate::platform_audio::{set_tunnel_device, tunnel_device};

/// What the operator entered, as saved.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TunnelSettings {
    pub(super) name: String,
    /// Path A as `address/prefix`, for example `10.0.0.20/24`.
    pub(super) path_a: String,
    /// Path B as `address/prefix`, or empty for a single-path device.
    pub(super) path_b: String,
    /// Channels each way.
    pub(super) channels: u16,
}

impl Default for TunnelSettings {
    fn default() -> Self {
        Self {
            name: "Superposition".to_owned(),
            path_a: String::new(),
            path_b: String::new(),
            channels: 16,
        }
    }
}

fn settings_path() -> PathBuf {
    crate::default_application_support().join("tunnel.json")
}

impl TunnelSettings {
    pub(super) fn load() -> Self {
        std::fs::read(settings_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| error.to_string())?;
        std::fs::write(settings_path(), bytes)
            .map_err(|error| format!("cannot save Tunnel settings: {error}"))
    }

    fn config(&self) -> Result<TunnelConfig, String> {
        let parse = |text: &str| -> Result<Interface, String> {
            let (address, prefix) = text
                .trim()
                .split_once('/')
                .ok_or_else(|| format!("`{text}` is not address/prefix"))?;
            let address: Ipv4Addr = address
                .parse()
                .map_err(|error| format!("`{address}`: {error}"))?;
            let prefix: u8 = prefix
                .parse()
                .ok()
                .filter(|prefix| *prefix <= 32)
                .ok_or_else(|| format!("`{prefix}` is not a prefix length 0–32"))?;
            Ok(Interface { address, prefix })
        };
        if !(1..=64).contains(&self.channels) {
            return Err("Tunnel channels must be 1–64".to_owned());
        }
        let b = if self.path_b.trim().is_empty() {
            None
        } else {
            Some(parse(&self.path_b)?)
        };
        Ok(TunnelConfig {
            name: self.name.trim().to_owned(),
            interfaces: Interfaces {
                a: parse(&self.path_a)?,
                b,
            },
            directory: crate::default_application_support().join("tunnel"),
            channels: TunnelChannels {
                inputs: self.channels,
                outputs: self.channels,
            },
        })
    }
}

/// The running Tunnel device as clients see it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TunnelStatus {
    pub(super) settings: TunnelSettings,
    /// `tunnel:<name>` while the device runs.
    device_id: Option<String>,
    /// The master's rate once adopted.
    sample_rate_hz: Option<u32>,
    ptp_locked: bool,
    /// Frames a Lambda insert adds at the current buffer size, once adopted.
    added_latency_frames: Option<u32>,
}

impl Host {
    pub(super) fn tunnel_status(&self) -> TunnelStatus {
        let device = tunnel_device();
        let status = device.as_ref().map(|device| device.status());
        let sample_rate_hz = status
            .as_ref()
            .and_then(sp_audio_io_tunnel::TunnelStatus::sample_rate_hz);
        TunnelStatus {
            settings: self.tunnel.clone(),
            device_id: device.as_ref().map(|device| device.id().to_string()),
            sample_rate_hz,
            ptp_locked: status.is_some_and(|status| status.is_locked()),
            added_latency_frames: sample_rate_hz
                .zip(BlockFrames::from_u32(self.buffer_frames))
                .map(|(rate, block)| AddedLatency::new(block, rate).frames),
        }
    }

    /// Starts the Tunnel device with these settings and saves them.
    pub(super) fn start_tunnel(&mut self, settings: TunnelSettings) -> Result<(), String> {
        if self.online {
            return Err("Stop the engine to start the Tunnel device".to_owned());
        }
        let device = settings
            .config()
            .and_then(|config| TunnelDevice::start(&config).map_err(|error| error.to_string()))
            .map_err(|error| format!("Tunnel device did not start: {error}"))?;
        settings.save()?;
        self.tunnel = settings;
        set_tunnel_device(Some(Arc::new(device)));
        self.refresh_audio_devices()
    }

    pub(super) fn stop_tunnel(&mut self) -> Result<(), String> {
        if self.online {
            return Err("Stop the engine to stop the Tunnel device".to_owned());
        }
        set_tunnel_device(None);
        self.refresh_audio_devices()
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::TunnelSettings;

    #[test]
    fn paths_parse_as_address_and_prefix() {
        let settings = TunnelSettings {
            path_a: " 10.0.0.20/24 ".into(),
            ..TunnelSettings::default()
        };
        let config = settings.config().expect("valid path A");
        assert_eq!(config.interfaces.a.address, Ipv4Addr::new(10, 0, 0, 20));
        assert_eq!(config.interfaces.a.prefix, 24);
        assert!(config.interfaces.b.is_none());
        for bad in ["10.0.0.20", "10.0.0.20/33", "host/24"] {
            let settings = TunnelSettings {
                path_a: bad.into(),
                ..TunnelSettings::default()
            };
            assert!(settings.config().is_err(), "{bad}");
        }
    }
}
