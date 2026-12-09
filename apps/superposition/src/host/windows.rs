//! Streamed windows for the web UI.
//!
//! Linux: plug-in editors, Windows installers and licence managers draw on the engine's private
//! Xvfb, and `sp-window-streamer` sends their pixels over a Unix socket. [`WindowStream`] holds
//! the one controller connection to it: a background thread reconnects every
//! [`RECONNECT_INTERVAL`], keeps an RGBA framebuffer per window, and logs what each frame
//! changed.
//!
//! The UI reaches the windows two ways:
//! - Host methods (`window.list`, `window.input`, `window.close`) through [`super::Host::call`].
//!   `windowsVersion` in `meters` moves when the list changes.
//! - `GET /window/frames?have=<id>.<version>,…` ([`WindowStream::frames`]) for the pixels, which
//!   never travel as JSON. The request waits until one of the named windows draws, then answers
//!   with only the pixels that changed since the client's versions, so a moving meter reaches
//!   the screen at once and costs a few hundred bytes instead of the whole window. The desktop
//!   shell serves it on a custom URI scheme, `--serve` over HTTP.

use std::{
    collections::{HashMap, VecDeque},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use sp_window_stream::{
    ClientMessage, InputEvent, PROTOCOL_VERSION, PointerButton, Rect, Role, ScrollAccumulator,
    ServerMessage, StreamedWindow, WindowId, WindowInfo, WindowKind, WindowStreamClient,
    WireMessage, keysym_for_char,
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
/// The longest a `/window/frames` request waits for a frame before it answers 204.
pub(crate) const FRAMES_WAIT: Duration = Duration::from_secs(1);
/// Most windows one `/window/frames` request may name.
const MAX_WATCHED_WINDOWS: usize = 64;
/// Bytes before the first rectangle in a frame body: width `u32`, height `u32`, version `u64`,
/// rectangle count `u32`, all little-endian.
const FRAME_HEADER_BYTES: usize = 20;
/// Bytes before each rectangle's pixels: x, y, width, height, each `u16` little-endian.
const RECT_HEADER_BYTES: usize = 8;
/// Finished frames per window that a client can catch up from by changes alone. A client
/// further behind gets the whole window.
const FRAME_LOG_LEN: usize = 32;
/// Above this many changed rectangles, a reply sends their bounding box instead.
const MAX_REPLY_RECTS: usize = 64;

/// The engine's connection to the window streamer. Cheap to clone; every clone shares it.
#[derive(Clone)]
pub(crate) struct WindowStream {
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    /// Signalled after every change to [`State`], to wake waiting `/window/frames` requests.
    changed: Condvar,
    stopped: AtomicBool,
}

#[derive(Default)]
struct State {
    connection: Option<Connection>,
    /// Bumps when the window list changes: a window opened, changed, or closed, or the
    /// connection came or went. Frames do not move it.
    version: u64,
    /// Numbers finished frames across all windows, so each frame's version is unique.
    frame_count: u64,
    /// Per window: its finished frames. Absent until the first.
    frames: HashMap<WindowId, FrameLog>,
    scroll: HashMap<WindowId, ScrollAccumulator>,
    /// The window that last took a press, which has the streamer's keyboard focus.
    focused: Option<WindowId>,
}

struct Connection {
    writer: UnixStream,
    client: WindowStreamClient,
}

/// One window's recent finished frames, oldest first: each frame's version and the
/// rectangles that changed since the frame before it. Cleared when the window's size changes,
/// since a client's older pixels no longer line up.
struct FrameLog {
    size: [usize; 2],
    frames: VecDeque<(u64, Vec<Rect>)>,
}

impl FrameLog {
    /// The newest frame's version.
    fn version(&self) -> u64 {
        self.frames.back().map_or(0, |&(version, _)| version)
    }

    /// Records a finished frame of a window now `size` pixels.
    fn push(&mut self, version: u64, size: [usize; 2], changed: Vec<Rect>) {
        if size != self.size {
            self.size = size;
            self.frames.clear();
        }
        if self.frames.len() == FRAME_LOG_LEN {
            self.frames.pop_front();
        }
        self.frames.push_back((version, changed));
    }

    /// What a client holding frame `have` must redraw to reach the newest one, or `None` when
    /// it needs the whole window: it has no frame, an unknown one, or one too old.
    fn changes_since(&self, have: u64) -> Option<Vec<Rect>> {
        let held = self
            .frames
            .iter()
            .position(|&(version, _)| version == have)?;
        let mut rects: Vec<Rect> = self
            .frames
            .iter()
            .skip(held + 1)
            .flat_map(|(_, changed)| changed.iter().copied())
            .collect();
        if rects.len() > MAX_REPLY_RECTS {
            rects = rects.into_iter().reduce(Rect::union).into_iter().collect();
        }
        Some(rects)
    }
}

/// What `GET /window/frames` answers.
#[derive(Debug, PartialEq)]
pub(crate) enum FrameResponse {
    /// 200: for each named window that drew since the client's version, its ID (`u32`
    /// little-endian) and its frame: [`FRAME_HEADER_BYTES`] of header, then each changed
    /// rectangle's [`RECT_HEADER_BYTES`] header and opaque RGBA8 rows, top to bottom. A client
    /// with no usable earlier frame gets one rectangle covering the whole window.
    Pixels(Vec<u8>),
    /// 204: none of the named windows drew before the wait ran out.
    Unchanged,
    /// 404: another path, or a malformed `have` list.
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
                changed: Condvar::new(),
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
                        shared.changed.notify_all();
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
        self.shared.changed.notify_all();
    }

    /// Moves whenever [`Self::windows`] changes.
    pub(super) fn version(&self) -> u64 {
        self.shared.lock().version
    }

    /// The windows worth showing, in ID order: never empty ones or toolkit decorations.
    pub(super) fn windows(&self) -> Vec<WindowInfo> {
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
            .cloned()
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

    /// Answers `GET <path>?<query>`: `/window/frames?have=<id>.<version>,…` (see
    /// [`parse_watched`]). Waits up to `wait` for one of the windows to draw past its version,
    /// then sends what changed in each.
    pub(crate) fn frames(&self, path: &str, query: Option<&str>, wait: Duration) -> FrameResponse {
        let Some(mut have) = parse_watched(query).filter(|_| path == "/window/frames") else {
            return FrameResponse::NotFound;
        };
        let mut body = Vec::new();
        if self.wait_for_frames(&mut have, wait, &mut body) {
            FrameResponse::Pixels(body)
        } else {
            FrameResponse::Unchanged
        }
    }

    /// Serves `GET /window/stream?have=…` after its head is sent: one message per change to the
    /// watched windows, until `write` fails or the stream stops. Each message is a length
    /// (`u32` little-endian) and a [`FrameResponse::Pixels`] body; an empty one every
    /// [`FRAMES_WAIT`] finds a client that has gone. Unlike [`Self::frames`], no new request
    /// sits between frames.
    pub(crate) fn stream_frames(
        &self,
        mut have: Vec<(WindowId, u64)>,
        mut write: impl FnMut(&[u8]) -> std::io::Result<()>,
    ) {
        while !self.shared.stopped.load(Ordering::Acquire) {
            let mut message = vec![0; 4];
            self.wait_for_frames(&mut have, FRAMES_WAIT, &mut message);
            let length = u32::try_from(message.len() - 4).unwrap_or(u32::MAX);
            message[..4].copy_from_slice(&length.to_le_bytes());
            if write(&message).is_err() {
                return;
            }
        }
    }

    /// Waits up to `wait` for a window in `have` to draw past its version there, then appends
    /// what changed in each such window to `body` and moves its version in `have` to the one
    /// sent. Returns whether anything was appended.
    fn wait_for_frames(
        &self,
        have: &mut [(WindowId, u64)],
        wait: Duration,
        body: &mut Vec<u8>,
    ) -> bool {
        let deadline = Instant::now() + wait;
        let start = body.len();
        let mut state = self.shared.lock();
        loop {
            state.frames_since(have, body);
            if body.len() > start {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || self.shared.stopped.load(Ordering::Acquire) {
                return false;
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// The windows a frames request watches and the version of each the client has drawn (0 for
/// none), from `have=<id>.<version>,…` in `query`. `None` when malformed or too many.
pub(crate) fn parse_watched(query: Option<&str>) -> Option<Vec<(WindowId, u64)>> {
    let have: Vec<(WindowId, u64)> = query
        .into_iter()
        .flat_map(|query| query.split('&'))
        .find_map(|pair| pair.strip_prefix("have="))
        .unwrap_or_default()
        .split(',')
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let (id, version) = entry.split_once('.')?;
            Some((WindowId(id.parse().ok()?), version.parse().ok()?))
        })
        .collect::<Option<_>>()?;
    (have.len() <= MAX_WATCHED_WINDOWS).then_some(have)
}

/// Appends `window`'s frame holding `rects` at `version` to a [`FrameResponse::Pixels`] body.
fn write_frame(body: &mut Vec<u8>, window: &StreamedWindow, version: u64, rects: &[Rect]) {
    let [width, height] = window.size().map(|side| u32::try_from(side).unwrap_or(0));
    let pixels: usize = rects
        .iter()
        .map(|rect| RECT_HEADER_BYTES + usize::from(rect.width) * usize::from(rect.height) * 4)
        .sum();
    body.reserve(4 + FRAME_HEADER_BYTES + pixels);
    body.extend_from_slice(&window.info().id.0.to_le_bytes());
    body.extend_from_slice(&width.to_le_bytes());
    body.extend_from_slice(&height.to_le_bytes());
    body.extend_from_slice(&version.to_le_bytes());
    // At most `MAX_REPLY_RECTS`, or one.
    body.extend_from_slice(&u32::try_from(rects.len()).unwrap_or(u32::MAX).to_le_bytes());
    for &rect in rects {
        for side in [rect.x, rect.y, rect.width, rect.height] {
            body.extend_from_slice(&side.to_le_bytes());
        }
        window.copy_rect(rect, body);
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
            self.changed.notify_all();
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
    /// Appends to a [`FrameResponse::Pixels`] `body` each window in `have` that drew past the
    /// version there, and moves that version to the one appended. A window that is gone or has
    /// not drawn yet is skipped.
    fn frames_since(&self, have: &mut [(WindowId, u64)], body: &mut Vec<u8>) {
        let Some(connection) = &self.connection else {
            return;
        };
        for (id, have) in have.iter_mut() {
            let (id, held) = (*id, *have);
            let (Some(window), Some(log)) = (connection.client.window(id), self.frames.get(&id))
            else {
                continue;
            };
            let version = log.version();
            if held == version {
                continue;
            }
            let [width, height] = window.size();
            let whole = Rect {
                x: 0,
                y: 0,
                width: u16::try_from(width).unwrap_or(u16::MAX),
                height: u16::try_from(height).unwrap_or(u16::MAX),
            };
            let area = |rect: &Rect| usize::from(rect.width) * usize::from(rect.height);
            let rects = log
                .changes_since(held)
                // Past half the window, one whole-window copy is smaller than the pieces.
                .filter(|rects| rects.iter().map(area).sum::<usize>() * 2 < area(&whole))
                .unwrap_or_else(|| vec![whole]);
            write_frame(body, window, version, &rects);
            *have = version;
        }
    }

    fn apply(&mut self, message: &ServerMessage) -> Result<(), String> {
        let connection = self.connection.as_mut().ok_or("not connected")?;
        connection
            .client
            .apply(message)
            .map_err(|error| error.to_string())?;
        match message {
            ServerMessage::Frame(frame) => {
                // A frame can arrive in several messages; its dirty rectangles add up until the
                // last one.
                if frame.complete
                    && let Some(window) = connection.client.window_mut(frame.window)
                {
                    self.frame_count += 1;
                    let size = window.size();
                    self.frames
                        .entry(frame.window)
                        .or_insert_with(|| FrameLog {
                            size,
                            frames: VecDeque::new(),
                        })
                        .push(self.frame_count, size, window.take_dirty());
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
                .map(|info| {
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
    use std::{os::unix::net::UnixListener, time::Duration};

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

    /// A [`WindowStream`] connected to a streamer socket in `directory`, and that socket's
    /// streamer end, past the engine's greeting.
    fn connect_to_fake_streamer(
        directory: &std::path::Path,
    ) -> (WindowStream, std::os::unix::net::UnixStream) {
        std::fs::create_dir_all(directory).expect("temp dir");
        let socket = directory.join("windows.sock");
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).expect("listen");
        let stream = WindowStream::connect(socket).expect("bridge");
        let (mut server, _) = listener.accept().expect("bridge connects");
        assert!(matches!(
            ClientMessage::read_from(&mut server, &mut Vec::new()),
            Ok(ClientMessage::Hello { .. })
        ));
        (stream, server)
    }

    /// Window 9's whole 4x1 frame, from `bgrx` (B, G, R, X per pixel).
    fn window_9_frame(encoder: &mut TileEncoder, sequence: u64, bgrx: &[u8]) -> ServerMessage {
        let tile = encoder
            .encode(bgrx, 16, tile_grid(4, 1).next().expect("one tile"))
            .expect("tile");
        ServerMessage::Frame(FrameUpdate {
            window: WindowId(9),
            sequence,
            width: 4,
            height: 1,
            keyframe: sequence == 1,
            complete: true,
            tiles: vec![tile],
        })
    }

    /// The stream sends window 9 whole, then only the pixel that changed: it tracks the version
    /// it sent, so the client never asks again.
    #[test]
    fn stream_sends_each_change_as_it_happens() {
        let directory =
            std::env::temp_dir().join(format!("sp-window-stream-{}", std::process::id()));
        let (stream, mut server) = connect_to_fake_streamer(&directory);
        let mut encoder = TileEncoder::new().expect("encoder");
        let mut bgrx = [0, 0, 255, 0, 255, 0, 0, 0].repeat(2);
        for message in [
            ServerMessage::Welcome {
                version: PROTOCOL_VERSION,
                client: ClientId(1),
            },
            ServerMessage::WindowList(vec![info(9, "Installer", 4, 1)]),
            window_9_frame(&mut encoder, 1, &bgrx),
        ] {
            message.write_to(&mut server).expect("send");
        }
        let (sender, messages) = std::sync::mpsc::channel::<Vec<u8>>();
        let streaming = {
            let stream = stream.clone();
            let have = super::parse_watched(Some("have=9.0")).expect("valid");
            std::thread::spawn(move || {
                stream.stream_frames(have, |message| {
                    sender
                        .send(message.to_vec())
                        .map_err(|_| std::io::ErrorKind::BrokenPipe.into())
                });
            })
        };
        // Skips heartbeats, then checks the length prefix and returns the body.
        let next = || loop {
            let message = messages
                .recv_timeout(Duration::from_secs(3))
                .expect("a message");
            let length = u32::from_le_bytes(message[..4].try_into().expect("4 bytes"));
            assert_eq!(length as usize, message.len() - 4);
            if length > 0 {
                break message[4..].to_vec();
            }
        };
        let whole = next();
        assert_eq!(
            whole.len(),
            4 + FRAME_HEADER_BYTES + 8 + 16,
            "window 9 whole"
        );
        bgrx[8..12].copy_from_slice(&[0, 255, 0, 0]);
        window_9_frame(&mut encoder, 2, &bgrx)
            .write_to(&mut server)
            .expect("send");
        assert_eq!(
            &next()[20..],
            &[1, 0, 0, 0, 2, 0, 0, 0, 1, 0, 1, 0, 0, 255, 0, 255],
            "one 1x1 rectangle at (2, 0): the green pixel"
        );

        stream.stop();
        drop(messages);
        streaming.join().expect("the stream ends once stopped");
        let _ = std::fs::remove_dir_all(&directory);
    }

    /// A streamer on a temporary socket sends one 4x1 window, then changes one pixel. A waiting
    /// request gets the first frame whole as soon as it arrives; a client holding it waits for
    /// the second and gets only that pixel.
    #[test]
    fn frames_wait_for_a_draw_and_send_only_what_changed() {
        let directory =
            std::env::temp_dir().join(format!("sp-window-bridge-{}", std::process::id()));
        let (stream, mut server) = connect_to_fake_streamer(&directory);
        let mut encoder = TileEncoder::new().expect("encoder");
        let mut frame = |sequence, bgrx: &[u8]| window_9_frame(&mut encoder, sequence, bgrx);
        // B, G, R, X per pixel: red, blue, red, blue.
        let mut bgrx = [0, 0, 255, 0, 255, 0, 0, 0].repeat(2);
        for message in [
            ServerMessage::Welcome {
                version: PROTOCOL_VERSION,
                client: ClientId(1),
            },
            ServerMessage::WindowList(vec![info(9, "Installer", 4, 1)]),
            frame(1, &bgrx),
        ] {
            message.write_to(&mut server).expect("send");
        }
        let path = "/window/frames";
        let wait = Duration::from_secs(2);
        let pixels = |response| match response {
            FrameResponse::Pixels(body) => body,
            other => panic!("expected pixels, got {other:?}"),
        };
        let body = pixels(stream.frames(path, Some("have=9.0"), wait));
        let first = u64::from_le_bytes(body[12..20].try_into().expect("8 bytes"));
        assert_eq!(
            &body[..12],
            &[9, 0, 0, 0, 4, 0, 0, 0, 1, 0, 0, 0],
            "window 9, 4x1"
        );
        assert_eq!(&body[20..24], &[1, 0, 0, 0], "one rectangle");
        assert_eq!(
            &body[4 + FRAME_HEADER_BYTES..],
            [
                [0, 0, 0, 0, 4, 0, 1, 0].as_slice(),
                &[255, 0, 0, 255, 0, 0, 255, 255].repeat(2)
            ]
            .concat(),
            "the whole window as opaque RGBA"
        );
        let held = format!("have=9.{first}");
        assert_eq!(
            stream.frames(path, Some(&held), Duration::ZERO),
            FrameResponse::Unchanged
        );
        let list_version = stream.version();

        // The third pixel turns green while a client holding the first frame waits.
        let waiting = {
            let stream = stream.clone();
            let held = held.clone();
            std::thread::spawn(move || stream.frames(path, Some(&held), wait))
        };
        bgrx[8..12].copy_from_slice(&[0, 255, 0, 0]);
        frame(2, &bgrx).write_to(&mut server).expect("send");
        let body = pixels(waiting.join().expect("waiting request"));
        assert_eq!(
            &body[20..],
            &[1, 0, 0, 0, 2, 0, 0, 0, 1, 0, 1, 0, 0, 255, 0, 255],
            "one 1x1 rectangle at (2, 0): the green pixel"
        );
        assert_eq!(
            stream.version(),
            list_version,
            "frames leave the list version"
        );
        assert!(
            matches!(
                stream.frames(path, Some(&format!("have=9.{}", first - 1)), Duration::ZERO),
                FrameResponse::Pixels(body) if body.len() == 4 + FRAME_HEADER_BYTES + 8 + 16
            ),
            "an unknown version gets the whole window"
        );
        assert_eq!(
            stream.frames(path, Some("have=8.0"), Duration::ZERO),
            FrameResponse::Unchanged,
            "a window that is gone never draws"
        );
        for (path, query) in [("/window/9/frame", "have=9.0"), (path, "have=9")] {
            assert_eq!(
                stream.frames(path, Some(query), Duration::ZERO),
                FrameResponse::NotFound
            );
        }

        stream.stop();
        let _ = std::fs::remove_dir_all(&directory);
    }
}
