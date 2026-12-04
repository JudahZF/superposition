//! Streamed windows for the web UI.
//!
//! Linux: plug-in editors, Windows installers and licence managers draw on the engine's private
//! Xvfb, and `sp-window-streamer` sends their pixels over a Unix socket. [`WindowStream`] holds
//! the one controller connection to it: a background thread reconnects every
//! [`RECONNECT_INTERVAL`], keeps an RGBA framebuffer per window, and counts changes so clients
//! poll cheaply.
//!
//! The UI reaches the windows two ways:
//! - Host methods (`window.list`, `window.input`, `window.close`) through [`super::Host::call`].
//! - `GET /window/<id>/frame[?have=<version>]` ([`WindowStream::frame`]) for the pixels, which
//!   never travel as JSON. The desktop shell serves it on a custom URI scheme, `--serve` over
//!   HTTP.

use std::{
    collections::HashMap,
    net::Shutdown,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sp_window_stream::{
    ClientMessage, InputEvent, PROTOCOL_VERSION, PointerButton, Role, ScrollAccumulator,
    ServerMessage, WindowId, WindowInfo, WindowKind, WindowStreamClient, WireMessage,
    keysym_for_char,
};

use super::Host;

#[cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        reason = "only Linux streams editors from a private display"
    )
)]
const RECONNECT_INTERVAL: Duration = Duration::from_secs(1);
/// A stalled streamer must not hold the state lock for long.
#[cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        reason = "only Linux streams editors from a private display"
    )
)]
const WRITE_TIMEOUT: Duration = Duration::from_secs(1);
/// Wheel input per notch, in CSS pixels (a DOM line is 40 of them).
const PIXELS_PER_NOTCH: f32 = 40.0;
/// Bytes before the pixels in a frame body: width `u32`, height `u32`, version `u64`, all
/// little-endian.
const FRAME_HEADER_BYTES: usize = 16;

/// The engine's connection to the window streamer. Cheap to clone; every clone shares it.
#[derive(Clone)]
pub(crate) struct WindowStream {
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    stopped: AtomicBool,
}

#[derive(Default)]
struct State {
    connection: Option<Connection>,
    /// Bumps on every change a client can see: a window opened, changed, or closed, a frame
    /// finished, or the connection came or went.
    version: u64,
    /// Per window: [`State::version`] when its last frame finished. Absent until the first.
    frames: HashMap<WindowId, u64>,
    scroll: HashMap<WindowId, ScrollAccumulator>,
    /// The window that last took a press, which has the streamer's keyboard focus.
    focused: Option<WindowId>,
}

struct Connection {
    writer: UnixStream,
    client: WindowStreamClient,
}

/// One streamed window as [`WindowStream::windows`] lists it.
pub(super) struct ListedWindow {
    pub(super) info: WindowInfo,
    /// 0 until the first frame finishes.
    pub(super) version: u64,
}

/// What `GET /window/<id>/frame` answers.
#[derive(Debug, PartialEq)]
pub(crate) enum FrameResponse {
    /// 200: [`FRAME_HEADER_BYTES`] of header, then opaque RGBA8 rows, top to bottom.
    Pixels(Vec<u8>),
    /// 204: the client's `have` version is current.
    Unchanged,
    /// 404: no such window or path.
    NotFound,
}

impl WindowStream {
    /// Starts the connection thread for the streamer listening at `socket`.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            dead_code,
            reason = "only Linux streams editors from a private display"
        )
    )]
    pub(crate) fn connect(socket: PathBuf) -> Result<Self, String> {
        let stream = Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                stopped: AtomicBool::new(false),
            }),
        };
        let shared = Arc::clone(&stream.shared);
        std::thread::Builder::new()
            .name("sp-window-stream".to_owned())
            .spawn(move || {
                while !shared.stopped.load(Ordering::Acquire) {
                    if let Ok(connection) = UnixStream::connect(&socket) {
                        // Any error ends the session; the streamer restarts with the display.
                        let _ = shared.session(connection);
                        shared.lock().disconnect();
                    }
                    std::thread::sleep(RECONNECT_INTERVAL);
                }
            })
            .map_err(|error| format!("cannot start the window stream thread: {error}"))?;
        Ok(stream)
    }

    /// Closes the connection and stops reconnecting.
    pub(crate) fn stop(&self) {
        self.shared.stopped.store(true, Ordering::Release);
        if let Some(connection) = &self.shared.lock().connection {
            let _ = connection.writer.shutdown(Shutdown::Both);
        }
    }

    /// Moves whenever [`Self::windows`] or any window's pixels change.
    pub(super) fn version(&self) -> u64 {
        self.shared.lock().version
    }

    /// The windows worth showing, in ID order: never empty ones or toolkit decorations.
    pub(super) fn windows(&self) -> Vec<ListedWindow> {
        let state = self.shared.lock();
        let Some(connection) = &state.connection else {
            return Vec::new();
        };
        connection
            .client
            .windows()
            .filter(|window| window.size().iter().all(|&side| side > 0))
            .map(sp_window_stream::StreamedWindow::info)
            .filter(|info| !is_decoration(info))
            .map(|info| ListedWindow {
                info: info.clone(),
                version: state.frames.get(&info.id).copied().unwrap_or(0),
            })
            .collect()
    }

    pub(super) fn window(&self, id: WindowId) -> Option<WindowInfo> {
        let state = self.shared.lock();
        Some(state.connection.as_ref()?.client.window(id)?.info().clone())
    }

    /// Forwards one UI input event to `window`.
    pub(super) fn input(&self, window: WindowId, input: WindowInput) -> Result<(), String> {
        let mut state = self.shared.lock();
        let state = &mut *state;
        let connection = state
            .connection
            .as_mut()
            .ok_or("the window streamer is not connected")?;
        if connection.client.window(window).is_none() {
            return Err(format!("window {} is gone", window.0));
        }
        let scroll = state
            .scroll
            .entry(window)
            .or_insert_with(|| ScrollAccumulator::new(PIXELS_PER_NOTCH));
        for event in input_events(window, input, scroll, &mut state.focused)? {
            connection.send(&ClientMessage::Input(event))?;
        }
        Ok(())
    }

    /// Asks a window to close as its title bar's close button would.
    pub(super) fn request_close(&self, window: WindowId) -> Result<(), String> {
        let mut state = self.shared.lock();
        state
            .connection
            .as_mut()
            .ok_or("the window streamer is not connected")?
            .send(&ClientMessage::Input(InputEvent::Close { window }))
    }

    /// Answers `GET <path>?<query>`: `/window/<id>/frame`, where `have=<version>` in the query
    /// skips the pixels while they are unchanged.
    pub(crate) fn frame(&self, path: &str, query: Option<&str>) -> FrameResponse {
        let Some(id) = path
            .strip_prefix("/window/")
            .and_then(|rest| rest.strip_suffix("/frame"))
            .and_then(|id| id.parse().ok())
            .map(WindowId)
        else {
            return FrameResponse::NotFound;
        };
        let have = query
            .into_iter()
            .flat_map(|query| query.split('&'))
            .find_map(|pair| pair.strip_prefix("have="))
            .and_then(|version| version.parse::<u64>().ok());
        let state = self.shared.lock();
        let (Some(window), Some(&version)) = (
            state
                .connection
                .as_ref()
                .and_then(|connection| connection.client.window(id)),
            state.frames.get(&id),
        ) else {
            return FrameResponse::NotFound;
        };
        if have == Some(version) {
            return FrameResponse::Unchanged;
        }
        let [width, height] = window.size().map(|side| u32::try_from(side).unwrap_or(0));
        let mut body = Vec::with_capacity(FRAME_HEADER_BYTES + window.rgba().len());
        body.extend_from_slice(&width.to_le_bytes());
        body.extend_from_slice(&height.to_le_bytes());
        body.extend_from_slice(&version.to_le_bytes());
        body.extend_from_slice(window.rgba());
        FrameResponse::Pixels(body)
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Greets the streamer as the controller and applies its messages until the connection
    /// ends.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(
            dead_code,
            reason = "only Linux streams editors from a private display"
        )
    )]
    fn session(&self, mut stream: UnixStream) -> Result<(), String> {
        let mut reader = stream.try_clone().map_err(|error| error.to_string())?;
        stream
            .set_write_timeout(Some(WRITE_TIMEOUT))
            .map_err(|error| error.to_string())?;
        ClientMessage::Hello {
            version: PROTOCOL_VERSION,
            role: Role::Controller,
            name: "Superposition".to_owned(),
        }
        .write_to(&mut stream)
        .map_err(|error| error.to_string())?;
        let client = WindowStreamClient::new().map_err(|error| error.to_string())?;
        {
            let mut state = self.lock();
            state.connection = Some(Connection {
                writer: stream,
                client,
            });
            state.version += 1;
        }
        let mut buffer = Vec::new();
        while !self.stopped.load(Ordering::Acquire) {
            let message = ServerMessage::read_from(&mut reader, &mut buffer)
                .map_err(|error| error.to_string())?;
            self.lock().apply(&message)?;
        }
        Ok(())
    }
}

#[cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        reason = "only Linux streams editors from a private display"
    )
)]
impl State {
    fn apply(&mut self, message: &ServerMessage) -> Result<(), String> {
        let connection = self.connection.as_mut().ok_or("not connected")?;
        connection
            .client
            .apply(message)
            .map_err(|error| error.to_string())?;
        match message {
            ServerMessage::Frame(frame) => {
                // Only this connection's pixels are served, so the dirty list is not needed;
                // draining it keeps it from growing.
                if let Some(window) = connection.client.window_mut(frame.window) {
                    window.take_dirty();
                }
                if frame.complete {
                    self.version += 1;
                    self.frames.insert(frame.window, self.version);
                }
            }
            ServerMessage::WindowList(_)
            | ServerMessage::WindowOpened(_)
            | ServerMessage::WindowChanged(_)
            | ServerMessage::WindowClosed(_) => {
                let client = &connection.client;
                self.frames.retain(|id, _| client.window(*id).is_some());
                self.scroll.retain(|id, _| client.window(*id).is_some());
                self.focused = self.focused.filter(|id| client.window(*id).is_some());
                self.version += 1;
            }
            ServerMessage::Welcome { .. }
            | ServerMessage::ControlStatus { .. }
            | ServerMessage::Error { .. } => {}
        }
        Ok(())
    }

    fn disconnect(&mut self) {
        self.connection = None;
        self.frames.clear();
        self.scroll.clear();
        self.focused = None;
        self.version += 1;
    }
}

impl Connection {
    fn send(&mut self, message: &ClientMessage) -> Result<(), String> {
        message
            .write_to(&mut self.writer)
            .map_err(|error| format!("cannot send to the window streamer: {error}"))
    }
}

/// A mouse button as the UI names it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) enum Button {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

impl From<Button> for PointerButton {
    fn from(button: Button) -> Self {
        match button {
            Button::Left => Self::Left,
            Button::Middle => Self::Middle,
            Button::Right => Self::Right,
            Button::Back => Self::Back,
            Button::Forward => Self::Forward,
        }
    }
}

/// One input event from the UI. Positions are window pixels (fractions allowed); wheel deltas
/// are CSS pixels, positive down and right.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum WindowInput {
    PointerMove {
        x: f64,
        y: f64,
    },
    PointerDown {
        x: f64,
        y: f64,
        button: Button,
    },
    PointerUp {
        x: f64,
        y: f64,
        button: Button,
    },
    Wheel {
        x: f64,
        y: f64,
        dx: f32,
        dy: f32,
    },
    /// A key by its DOM `KeyboardEvent.key`: a named key such as `Enter` or `Shift`, or one
    /// character for a shortcut. Plain typing arrives as [`WindowInput::Text`].
    Key {
        key: String,
        down: bool,
    },
    Text {
        text: String,
    },
}

/// The streamer events for one UI event. A press in a window that lacks keyboard focus focuses
/// it first.
fn input_events(
    window: WindowId,
    input: WindowInput,
    scroll: &mut ScrollAccumulator,
    focused: &mut Option<WindowId>,
) -> Result<Vec<InputEvent>, String> {
    Ok(match input {
        WindowInput::PointerMove { x, y } => vec![InputEvent::PointerMove {
            window,
            x: pixel(x),
            y: pixel(y),
        }],
        WindowInput::PointerDown { x, y, button } | WindowInput::PointerUp { x, y, button } => {
            let pressed = matches!(input, WindowInput::PointerDown { .. });
            let focus = (pressed && focused.replace(window) != Some(window))
                .then_some(InputEvent::Focus { window });
            focus
                .into_iter()
                .chain([InputEvent::PointerButton {
                    window,
                    x: pixel(x),
                    y: pixel(y),
                    button: button.into(),
                    pressed,
                }])
                .collect()
        }
        WindowInput::Wheel { x, y, dx, dy } => scroll
            .push(dx, dy)
            .map(|(dx, dy)| InputEvent::Scroll {
                window,
                x: pixel(x),
                y: pixel(y),
                dx,
                dy,
            })
            .into_iter()
            .collect(),
        WindowInput::Key { key, down } => vec![InputEvent::Key {
            window,
            keysym: keysym(&key).ok_or_else(|| format!("unsupported key `{key}`"))?,
            pressed: down,
        }],
        WindowInput::Text { text } if text.is_empty() => Vec::new(),
        WindowInput::Text { text } => vec![InputEvent::Text { window, text }],
    })
}

/// The X keysym for a DOM `KeyboardEvent.key`. Characters map lower-case: Shift travels as its
/// own key.
fn keysym(key: &str) -> Option<u32> {
    let named = match key {
        "Enter" => 0xff0d,
        "Escape" => 0xff1b,
        "Tab" => 0xff09,
        "Backspace" => 0xff08,
        "Delete" => 0xffff,
        "Insert" => 0xff63,
        "Home" => 0xff50,
        "End" => 0xff57,
        "PageUp" => 0xff55,
        "PageDown" => 0xff56,
        "ArrowLeft" => 0xff51,
        "ArrowUp" => 0xff52,
        "ArrowRight" => 0xff53,
        "ArrowDown" => 0xff54,
        "Shift" => 0xffe1,
        "Control" => 0xffe3,
        "Alt" => 0xffe9,
        // `Super_L`; macOS workers would read it as Command.
        "Meta" => 0xffeb,
        _ => {
            if let Some(number) = key.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
                // F1 is 0xffbe; X numbers function keys up to F35.
                return (1..=35).contains(&number).then(|| 0xffbe + number - 1);
            }
            let mut chars = key.chars();
            let (Some(character), None) = (chars.next(), chars.next()) else {
                return None;
            };
            let mut lower = character.to_lowercase();
            let character = match (lower.next(), lower.next()) {
                (Some(lower), None) => lower,
                _ => character,
            };
            return Some(keysym_for_char(character));
        }
    };
    Some(named)
}

/// A window-pixel coordinate, saturated to the protocol's range (drags may leave the window).
#[allow(
    clippy::cast_possible_truncation,
    reason = "clamped to the i16 range before the cast; NaN casts to 0"
)]
fn pixel(value: f64) -> i16 {
    value
        .round()
        .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
}

/// Untitled, very thin top-level windows are decorations a toolkit draws itself, such as JUCE's
/// drop shadows, which Wine maps as separate windows and fills black. Editors and dialogs are
/// never this thin.
fn is_decoration(info: &WindowInfo) -> bool {
    const THIN: u16 = 32;
    info.title.trim().is_empty() && info.rack.is_none() && info.width.min(info.height) <= THIN
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum KindView {
    Normal,
    Popup,
}

/// One entry of `window.list`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WindowView {
    id: u32,
    kind: KindView,
    title: String,
    /// Position on the private display; place a popup by its offset from `parentId`.
    x: i16,
    y: i16,
    width: u16,
    height: u16,
    /// The window a popup or dialog belongs to.
    parent_id: Option<u32>,
    /// The plug-in slot whose editor this is.
    rack_id: Option<String>,
    slot_id: Option<String>,
    /// Pixel version for `/window/<id>/frame?have=`; 0 until the first frame.
    version: u64,
}

#[derive(Serialize)]
pub(super) struct WindowList {
    windows: Vec<WindowView>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct WindowRef {
    window_id: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct WindowInputCall {
    window_id: u32,
    event: WindowInput,
}

impl Host {
    fn window_stream(&self) -> Result<&WindowStream, String> {
        self.windows
            .as_ref()
            .ok_or_else(|| "streamed windows are unavailable on this engine".to_owned())
    }

    /// `window.list`.
    pub(super) fn list_windows(&self) -> WindowList {
        let windows = self
            .windows
            .as_ref()
            .map_or_else(Vec::new, WindowStream::windows);
        let model = &self.controller.document().model;
        WindowList {
            windows: windows
                .into_iter()
                .map(|ListedWindow { info, version }| {
                    let slot = self.editor_slot(&info).map(|(rack, slot)| {
                        let rack = &model.racks[rack];
                        (rack.id.0.clone(), rack.slots[slot].id.0.clone())
                    });
                    let (rack_id, slot_id) = slot.unzip();
                    WindowView {
                        id: info.id.0,
                        kind: match info.kind {
                            WindowKind::Normal => KindView::Normal,
                            WindowKind::Popup => KindView::Popup,
                        },
                        title: info.title,
                        x: info.x,
                        y: info.y,
                        width: info.width,
                        height: info.height,
                        parent_id: info.transient_for.map(|parent| parent.0),
                        rack_id,
                        slot_id,
                        version,
                    }
                })
                .collect(),
        }
    }

    /// `window.input`.
    pub(super) fn window_input(&self, call: WindowInputCall) -> Result<(), String> {
        self.window_stream()?
            .input(WindowId(call.window_id), call.event)
    }

    /// `window.close`: a plug-in editor closes through its worker, which keeps the slot's
    /// editor state and takes a final picture; any other window gets `WM_DELETE_WINDOW`.
    pub(super) fn close_window(
        &mut self,
        WindowRef { window_id }: WindowRef,
    ) -> Result<(), String> {
        let stream = self.window_stream()?;
        let id = WindowId(window_id);
        let info = stream
            .window(id)
            .ok_or_else(|| format!("window {window_id} is gone"))?;
        let Some((rack, slot)) = self.editor_slot(&info) else {
            return stream.request_close(id);
        };
        let running = self.online;
        self.product_mut()?
            .set_native_editor_open(rack, slot, false, running)
    }

    /// The `(rack, slot)` whose editor `info` is. Workers tag windows with their process ID and
    /// worker-local slot; the rack tag goes stale after a live rack move, the process ID never.
    #[cfg(target_os = "linux")]
    fn editor_slot(&self, info: &WindowInfo) -> Option<(usize, usize)> {
        if info.kind != WindowKind::Normal {
            return None;
        }
        let owner = (info.pid?, usize::try_from(info.slot?).ok()?);
        let product = self.product.as_ref().ok()?;
        self.controller
            .document()
            .model
            .racks
            .iter()
            .enumerate()
            .find_map(|(rack, model_rack)| {
                (0..model_rack.slots.len())
                    .find(|&slot| product.editor_window_owner(rack, slot) == Some(owner))
                    .map(|slot| (rack, slot))
            })
    }

    /// macOS editors are native worker windows, never streamed here.
    #[cfg(not(target_os = "linux"))]
    #[allow(clippy::unused_self, reason = "matches the Linux signature")]
    fn editor_slot(&self, _info: &WindowInfo) -> Option<(usize, usize)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::{
        os::unix::net::UnixListener,
        time::{Duration, Instant},
    };

    use sp_window_stream::{
        ClientId, ClientMessage, FrameUpdate, InputEvent, PROTOCOL_VERSION, PointerButton,
        ScrollAccumulator, ServerMessage, TileEncoder, WindowId, WindowInfo, WindowKind,
        WireMessage, tile_grid,
    };

    use super::{
        FRAME_HEADER_BYTES, FrameResponse, PIXELS_PER_NOTCH, WindowInput, WindowStream,
        input_events, is_decoration, keysym,
    };

    fn info(id: u32, title: &str, width: u16, height: u16) -> WindowInfo {
        WindowInfo {
            id: WindowId(id),
            kind: WindowKind::Normal,
            title: title.into(),
            x: 0,
            y: 0,
            width,
            height,
            rack: None,
            slot: None,
            pid: None,
            transient_for: None,
        }
    }

    #[test]
    fn ui_input_maps_to_streamer_events() {
        let window = WindowId(3);
        let mut scroll = ScrollAccumulator::new(PIXELS_PER_NOTCH);
        let mut focused = None;
        let mut events = |json: &str| {
            let input: WindowInput = serde_json::from_str(json).expect("valid input");
            input_events(window, input, &mut scroll, &mut focused)
        };
        let press = |pressed| InputEvent::PointerButton {
            window,
            x: 10,
            y: -2,
            button: PointerButton::Right,
            pressed,
        };
        let down = r#"{"type":"pointerDown","x":9.6,"y":-2.4,"button":"right"}"#;
        assert_eq!(
            events(down),
            Ok(vec![InputEvent::Focus { window }, press(true)]),
            "the first press focuses the window"
        );
        assert_eq!(events(down), Ok(vec![press(true)]), "already focused");
        assert_eq!(
            events(r#"{"type":"pointerUp","x":9.6,"y":-2.4,"button":"right"}"#),
            Ok(vec![press(false)])
        );
        assert_eq!(
            events(r#"{"type":"pointerMove","x":1e9,"y":-1e9}"#),
            Ok(vec![InputEvent::PointerMove {
                window,
                x: i16::MAX,
                y: i16::MIN
            }]),
            "drags far outside the window saturate"
        );
        let wheel = r#"{"type":"wheel","x":5,"y":6,"dx":0,"dy":30}"#;
        assert_eq!(events(wheel), Ok(Vec::new()), "less than a notch waits");
        assert_eq!(
            events(wheel),
            Ok(vec![InputEvent::Scroll {
                window,
                x: 5,
                y: 6,
                dx: 0,
                dy: 1
            }])
        );
        assert_eq!(
            events(r#"{"type":"key","key":"C","down":true}"#),
            Ok(vec![InputEvent::Key {
                window,
                keysym: u32::from('c'),
                pressed: true
            }])
        );
        assert_eq!(
            events(r#"{"type":"text","text":"é"}"#),
            Ok(vec![InputEvent::Text {
                window,
                text: "é".to_owned()
            }])
        );
        assert!(events(r#"{"type":"key","key":"Unidentified","down":true}"#).is_err());
        assert!(
            serde_json::from_str::<WindowInput>(r#"{"type":"pointerMove","x":1,"y":2,"z":3}"#)
                .is_err(),
            "unknown fields are refused"
        );
    }

    #[test]
    fn dom_keys_map_to_keysyms() {
        assert_eq!(keysym("Enter"), Some(0xff0d));
        assert_eq!(keysym("Shift"), Some(0xffe1));
        assert_eq!(keysym("F1"), Some(0xffbe));
        assert_eq!(keysym("F12"), Some(0xffc9));
        assert_eq!(keysym("a"), Some(u32::from('a')));
        assert_eq!(keysym("Dead"), None);
        assert_eq!(keysym("F0"), None);
    }

    #[test]
    fn only_untitled_thin_windows_are_decorations() {
        assert!(is_decoration(&info(1, "", 615, 20)));
        assert!(!is_decoration(&info(1, "", 400, 300)));
        assert!(!is_decoration(&info(1, "Toolbar", 615, 20)));
    }

    /// A streamer on a temporary socket sends one 2x1 window; its frame is served once, then
    /// skipped while the client already has that version.
    #[test]
    fn frames_are_served_once_per_version() {
        let directory =
            std::env::temp_dir().join(format!("sp-window-bridge-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("temp dir");
        let socket = directory.join("windows.sock");
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).expect("listen");
        let stream = WindowStream::connect(socket.clone()).expect("bridge");
        let (mut server, _) = listener.accept().expect("bridge connects");
        let mut buffer = Vec::new();
        assert!(matches!(
            ClientMessage::read_from(&mut server, &mut buffer),
            Ok(ClientMessage::Hello { .. })
        ));
        // B, G, R, X per pixel: red then blue.
        let bgrx = [0, 0, 255, 0, 255, 0, 0, 0];
        let tile = TileEncoder::new()
            .expect("encoder")
            .encode(&bgrx, 8, tile_grid(2, 1).next().expect("one tile"))
            .expect("tile");
        for message in [
            ServerMessage::Welcome {
                version: PROTOCOL_VERSION,
                client: ClientId(1),
            },
            ServerMessage::WindowList(vec![info(9, "Installer", 2, 1)]),
            ServerMessage::Frame(FrameUpdate {
                window: WindowId(9),
                sequence: 1,
                width: 2,
                height: 1,
                keyframe: true,
                complete: true,
                tiles: vec![tile],
            }),
        ] {
            message.write_to(&mut server).expect("send");
        }
        let path = "/window/9/frame";
        let deadline = Instant::now() + Duration::from_secs(2);
        let body = loop {
            if let FrameResponse::Pixels(body) = stream.frame(path, None) {
                break body;
            }
            assert!(Instant::now() < deadline, "the frame never arrived");
            std::thread::sleep(Duration::from_millis(5));
        };
        let version = u64::from_le_bytes(body[8..16].try_into().expect("8 bytes"));
        assert_eq!(&body[..8], &[2, 0, 0, 0, 1, 0, 0, 0], "width 2, height 1");
        assert_eq!(
            &body[FRAME_HEADER_BYTES..],
            &[255, 0, 0, 255, 0, 0, 255, 255],
            "opaque RGBA"
        );
        assert_eq!(stream.version(), version, "the frame was the last change");
        assert_eq!(
            stream.frame(path, Some(&format!("have={version}"))),
            FrameResponse::Unchanged
        );
        assert!(matches!(
            stream.frame(path, Some(&format!("have={}", version - 1))),
            FrameResponse::Pixels(_)
        ));
        assert_eq!(
            stream.frame("/window/8/frame", None),
            FrameResponse::NotFound
        );
        assert_eq!(
            stream.frame("/window/x/frame", None),
            FrameResponse::NotFound
        );

        stream.stop();
        let _ = std::fs::remove_dir_all(&directory);
    }
}
