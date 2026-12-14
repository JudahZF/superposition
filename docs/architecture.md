# Architecture

## Purpose, status, and boundary

Superposition is a macOS and Linux audio host (on Linux, also for Windows VST3 plug-ins under Wine) that treats plug-ins as untrusted, latency-sensitive native code. The host process owns session orchestration, device integration, scheduling, UI coordination, persistence, and recovery policy; helpers own the code paths that load VST3 bundles.

This repository is an alpha, not a certified product. It has fixed shared-memory protocol/layout types, helper-only VST3 scanning, retained serial-rack workers, and a duplex product mixer/endpoint composition. The desktop app can select independent input/output devices and per-rack mono/stereo channels, dispatch audio and bounded MIDI to indexed rack workers, mix validated completions, edit normalized parameters, persist component/controller state, open or focus worker-owned native-editor windows, and replace a failed rack worker on its alternate stable bank. Long-running hardware timing evidence remains incomplete.

## Rack topology and failure scope

A project is modeled as ordered racks. A rack is the intended isolation and recovery unit: it owns its plug-in chain, routing configuration, parameter scenes, and worker lifecycle. The alpha topology deliberately excludes arbitrary split/recombine paths, feedback, and general plug-in delay compensation. A plug-in may take a stereo sidechain from a physical input pair, in the same block, or from another rack's post-fader output, one block late. That delay keeps racks independent and parallel, so sidechains need no cycle check.

The product supervisor starts one retained worker per loaded rack (one per segment of a [mixed rack](#mixed-racks)) and places a gate between that worker and the real-time graph. Explicit rack indices are retained even when only a sparse subset of racks has workers. The gate accepts only a live generation and block ticket. A deadline miss abandons the request, renders rack-local fallback, and requests recovery before that bank can be reused. A crash or malformed result also closes the gate immediately. The dispatcher publishes the current input block, then validates stereo completion metadata, bounded MIDI and automation, ticket identity, and finite output within the callback deadline. Each rack pre-maps two stable banks. On a worker fault, a lock-free control/callback handshake quiesces that rack, the supervisor reaps the old worker and starts one replacement on the alternate bank with the suspected slot deactivated, and the callback switches generations at a block boundary. The retired bank is reset only after the old worker is gone; unaffected racks continue dispatching throughout.

## Device I/O

`ProductRenderer` and the rack dispatcher live in the platform-neutral `sp-audio-io` crate. Each backend owns its streams and an endpoint with the same inherent API, so the app selects one through `platform_audio`. A session runs at 48 or 96 kHz (`sample_rate_hz` in its audio settings); the renderer times scene ramps, MIDI offsets, and worker deadlines at that rate, and an endpoint refuses to start at any other.

### macOS: direct AUHAL

macOS uses the direct AUHAL boundary in `sp-audio-io-macos`; `cpal` is not a workspace dependency. The C shim creates `kAudioUnitSubType_HALOutput`, binds the selected route, captures input through `AudioUnitRender`, and installs an interleaved `f32` playback callback. Product operation uses 48 kHz and 32/64/128/256-frame buffers, with up to 64 physical channels and mono/stereo routes per rack. `ProductRenderer` dispatches gathered rack inputs, each sidechained slot's aux audio, and callback-safe CoreMIDI events to workers, mixes valid completions to their selected output channels, and enforces native callback retirement before Rust drops the renderer. Separate input/output devices use a private CoreAudio aggregate with drift compensation; the host does not implement its own cross-device resampler. AUHAL runs at 48 kHz only. Device support and timing still require live validation.

### Linux: JACK

Linux uses JACK (PipeWire's JACK library or jackd) through `quanta-audio-io`, in `sp-audio-io-linux`. JACK exposes one device, the server, which owns the rate and quantum: a route starts only when they equal the session rate and block size (set the PipeWire quantum with `pw-metadata -n settings 0 clock.force-quantum N`). The callback interleaves JACK's planar ports into preallocated buffers for the renderer. `quanta-audio-io` keeps the callback until the stream is dropped and deactivates JACK before freeing it, so the callback returns the renderer from its `Drop`; a stopped endpoint keeps its renderer exactly as on macOS. If the JACK server died, the callback is leaked and the endpoint latches a fault.

[ADR 0010](adr/0010-direct-auhal-backend.md) records this deliberate deviation from the original `cpal` recommendation.

## Device I/O: Tunnel

`sp-audio-io-tunnel` makes Superposition a Tunnel device, so a Tunnel mixer such as Lambda can use its racks as inserts and send-returns. It embeds `tunnel-host` and `tunnel-device` at Lambda's revision. `TunnelDevice` runs for as long as the app wants Tunnel and declares two endpoints with persistent IDs: "Superposition inputs" (sink) and "Superposition outputs" (source), each with up to 64 channels. The Tunnel master adopts the device and makes every route; Superposition only exposes the endpoints. `TunnelAudioEndpoint` implements `AudioEndpoint` with the same inherent API as the JACK endpoint. Its device ID is `tunnel:<device name>`.

A Tunnel session is clocked by Tunnel: one cycle of 12 or 24 frames on the Tunnel network thread. That is too short for worker round trips, so the session has two halves. On the network thread, the device's audio app only converts 24-bit samples and moves whole cycles through two preallocated SPSC rings; it does not allocate, lock, or wait, and it wakes the render thread with `Thread::unpark` when a product block is complete. The render thread (`SCHED_FIFO` through `AudioThreadPolicy`, ordinary scheduling when denied) takes 32–256 frames from the input ring, runs `ProductRenderer` once, and pushes the output.

The network side plays a lead-in of silence before it reads the output ring. Output media time `t` therefore always carries the input presented at `t − latency`, with latency = 2 × block + 24 frames: one block to gather input, up to one block for the render (workers have 75 % of a block), and the largest Tunnel cycle, because blocks and cycles do not divide. The latency is fixed for the session, whatever cycle the master chooses, and the app reports it so a Lambda insert can compensate; Tunnel flow latencies come on top. At 96 kHz a 64-frame block adds 152 frames (1.58 ms). There is one clock, so there is no drift and no resampling.

Output that is late plays as silence for the missing frames, counts as an underrun, and is discarded when it comes, so later frames keep the latency. An input cycle that does not fit (the render thread is far behind) counts as an overrun and starts a resync: the render thread drops stale input, the network side drops stale output, and the lead-in plays again. In `CallbackTelemetry` a callback is one product block (`rendered` or `silenced`) or one underrun or overrun cycle (`invalid_bytes`). Stopping stops the render thread and returns the original renderer; if the thread does not finish, the endpoint latches a fault. The simulator test runs the same adapter with the render step inside the cycle (`InlineApp`), because the simulator runs in virtual time on one thread.

## Data and control planes

The data plane uses `#[repr(C)]`, fixed-layout `SharedBank` mappings. A bank contains the protocol header, fixed rack descriptors, fixed-capacity block slots, and an atomic parameter-feedback sidecar; it contains no Rust references, heap containers, strings, or Rust enum fields. Each block slot holds the rack input, a stereo sidechain region for each of the eight plug-in slots, the output, and bounded MIDI and events. A request bitmask marks the sidechain regions written for that block; the worker feeds silence to an active sidechain input whose region is not marked. See [real-time safety](realtime-safety.md) for the copy paths. Payload is written before a release publication, and the peer acquire-loads the state before it reads that payload. Slot tickets carry generation and sequence; a stale completion is rejected rather than mixed.

`sp-shared-memory-os` creates a named POSIX mapping sized to exactly one `SharedBank`, initializes it before handing its name to a worker, and gives the mapping's owner access only through the safe protocol APIs. macOS uses the continuous Mach clock and `os_sync` address waits; Linux uses `/dev/shm`, `CLOCK_MONOTONIC` nanoseconds, and a process-shared futex on the request-wake word. The product dispatcher has preallocated per-rack output buffers and uses that clock to bound completion observation.

A Windows plug-in worker runs under Wine against a Linux host. It is the same worker built for `x86_64-pc-windows-gnu`; it opens the host's bank through Wine's `Z:` drive (`Z:\dev\shm\<name>`), which Wine backs with a shared mapping of the same pages. Wine traps raw Linux syscalls from PE code, so the futex wait/wake, the `CLOCK_MONOTONIC` clock, and `SCHED_FIFO` come from `sp_wine_bridge`: a builtin PE DLL with a unixlib (`crates/sp-shared-memory-os/wine`, built by `cargo xtask wine-bridge`). Wine pairs the two halves only when it finds the DLL through `WINEDLLPATH` in its `x86_64-windows`/`x86_64-unix` layout. `cargo xtask wine-check` runs the Windows client under Wine against a Linux bank and times the round trips. The bank layout has only fixed-width fields, so both builds validate the same header.

`cargo xtask windows-helpers` puts `sp-plugin-worker.exe` and `sp-plugin-scanner.exe` in `<helpers>/windows/` and the bridge in `<helpers>/wine-bridge/`, beside the native helpers. With them and Wine present, `ProductRuntime` keeps one `sp_wine::WineEnvironment`: the shared prefix (`<app support>/wine`, or `SUPERPOSITION_WINE_PREFIX`), the private display, and one persistent `wineserver`. The prefix is prepared on first use (scan, worker launch, or installer); a stale server from a crashed host is ended first, and Wine Mono and Gecko are not installed automatically. A display restart restarts the server, so Windows workers recover on the new display. Every Wine process gets `WINEPREFIX`, `WINEDLLPATH` (the bridge), `WINEDEBUG=-all`, and the private `DISPLAY` and `XAUTHORITY`, never `WAYLAND_DISPLAY`. It also gets `LIBGL_ALWAYS_SOFTWARE=1` and `VK_LOADER_DRIVERS_SELECT=lvp_icd*` (`sp_wine::SOFTWARE_RENDERING`): the private display has no GPU, but Mesa and the Vulkan loader probe the host's GPU first, and Wine's desktop process waits seconds for a GPU in runtime suspend, so the first Windows worker would start that late. A Windows worker starts as `wine <helpers>/windows/sp-plugin-worker.exe --worker … --sample-rate <rate> --bundle Z:\…\Plugin.vst3`; bank names are unchanged, and every bundle path the worker sees goes through `Z:`. Wine keeps the process the supervisor started, so its PID, stdio, and kill work as for a native worker. With a warm server, the worker answers its first health request in about 0.1 s.

A rack with a Windows plug-in is pipelined: the dispatcher publishes its request after the block's observation pass and mixes the result one block later, under the same deadline and fallback rules, and delays the rack's dry path by one block so fallback and bypass stay aligned. Other racks keep the same-block deadline. Audio start marks these racks pipelined (`ProductRenderer::set_rack_pipelined`) from their first block, and a live layout change adds their lanes with `with_pipelined(true)`. Setup's Diagnostics lists these racks with the extra block of latency.

### Mixed racks

A rack may mix Linux and Windows plug-ins. Each run of same-platform slots is a segment with its own worker and bank pair; a missing plug-in joins the segment before it. The host's lane is the first segment's worker, pipelined, and the host never sends audio to the others. After its own plug-ins, a segment's worker forwards the block to the next segment's active bank (`sp_shared_memory_os::ChainLink`), waits for it, and completes its own request with the result, so all segments run in series inside the one extra block. Each worker numbers its slots from 0: it forwards the events and sidechains of later slots renumbered, and MIDI to every segment. A forwarded request carries the rack request's publication tick, one hop margin earlier per segment (an eighth of the block, at least 100 µs). Each segment waits until its own read deadline, less one margin, and forwards that time as the next request's read deadline, so a segment finishes before the one waiting on it (`sp_shared_memory_os::Hop`). A request's read deadline is its publication tick plus `deadline_offset_ticks`, or one block period when the offset is zero, as Superposition's dispatcher sends it. A waiting link spins for 200 µs, then sleeps in 100 µs slices; a Windows worker yields instead, because a short sleep under Wine lasts a millisecond. Each bank header carries the worker's own plug-in latency and its total, which includes the segments after it, so the host's dry path follows the whole chain.

The host starts later segments first, last to first, and then points each worker at the next with the `Rechain` control operation (a bank name, the next segment's first slot, and a skipped latency), each followed by a health request that fences the worker's latency publication. Control operations go to the worker that runs the slot, with its own slot number. A later segment fails when its worker exits or stops its heartbeat, or when the worker before it misses its deadline: that worker then plays its own output delayed by the downstream latency (a preallocated delay line) and increments `chain_link_failures` in its bank header, which the host polls. The host stops the failed worker, rechains the worker before it past the stopped segment, which then forwards its output delayed by the skipped latency, so the segments after it keep processing and the rack's latency does not change, and starts a replacement on the segment's other bank with the saved states. A new link forgives up to 32 misses before the next segment is first heard, because a worker's first blocks can be slow; a new segment is heard after three good blocks and fades in over 16 samples. A segment that fails three times in ten seconds stays bypassed until the rack reloads. The first segment's worker recovers as any rack worker: the whole rack plays its dry fallback meanwhile, and the new worker is rechained before the lane switches to it. In-place slot edits do not apply to mixed racks; an edit rebuilds the rack. When a plug-in in a mixed rack asks for a planned restart (`kReloadComponent` or `kIoChanged`), the host reads the request from that segment's bank and reloads the whole rack live: it captures the plug-ins' live states, starts new workers for every segment, and switches the lane to them while the other racks play on. A rack reloads at most three times in ten seconds; after that it keeps its current workers until the user reloads it. The segments live only in the running rack: a session stores its plug-ins, and the split follows each plug-in's cataloged platform.

Workers set plug-ins up for one sample rate, passed as `--sample-rate` (48000 or 96000), which also sizes the processing thread's scheduling policy. Audio start restarts any rack worker that runs at another rate, with its captured state.

On Linux the processing thread requests `SCHED_FIFO` (priority `SUPERPOSITION_RT_PRIORITY`, default 70). Without `RLIMIT_RTPRIO`, a native thread asks rtkit on the system bus for `SCHED_RR` (at most rtkit's `MaxRealtimePriority`, after lowering `RLIMIT_RTTIME` to rtkit's limit). rtkit answers over D-Bus, too slowly for a block, so the thread asks once, when its policy is created before audio starts, and keeps `SCHED_RR` until it exits. A Wine worker cannot reach rtkit itself, so the host asks rtkit for the worker's processing thread, which it finds by name (Wine passes thread names to Linux). The host asks only when `RLIMIT_RTPRIO` does not permit the priority: with the limit the worker sets `SCHED_FIFO` itself, and rtkit would replace that with its own lower `SCHED_RR` and a reset-on-fork flag that the worker cannot clear. A worker that cannot leave real-time scheduling for that reason keeps it. The JACK endpoint likewise asks rtkit for its callback thread when the JACK library left it at ordinary priority, as PipeWire's JACK library can. If both are denied, the thread keeps ordinary scheduling and warns once; `SUPERPOSITION_REQUIRE_REALTIME=1` makes that an error. It receives no control IPC and does not launch, log, allocate, or sleep from the callback path.

`SharedBank::new` builds the fixed layout in a box, field by field. The mapping
creator copies that initialized bank into its exclusive mapping; replacement
does the same only after the old worker exits. The product endpoint separately
retains its original renderer across a successful stop. It makes the renderer
available for a later start only after native callback retirement is proven;
uncertain teardown latches a fault and prevents endpoint reuse.
When audio starts after a bank handoff, the app supplies the active bank index
with both mappings; it rejects an unfinished handoff instead of assuming bank 0.
While stopped, only the retained endpoint can acknowledge recovery for a rack
whose signal it still owns. This keeps the app from advancing that handshake
through a second path.

The separate control plane is reserved for discovery, helper lifecycle, parameters, state transfer, diagnostics, and UI requests. It may use ordinary IPC and persistence, but it cannot be a dependency of callback progress.

Each worker's control channel is its stdin and stdout: length-prefixed `sp-protocol` frames, requests in and responses out, one request at a time. The same pipes work on macOS, on Linux, and for a Windows worker under Wine, whose standard handles are the host's pipes (Wine's `AF_UNIX` support to a Linux peer is not relied on). Before any plug-in loads, the worker moves the inherited streams to private descriptors and points its standard output at standard error, and on Windows also moves loaded C runtimes' descriptor 1, so plug-in output cannot corrupt a frame. Reader threads on both ends collect whole frames, so a missed deadline never leaves half a frame in a pipe; after an error the host stops using that worker's pipes. The first health response follows the worker's first plug-in load and may take up to the long control deadline. When the host closes the channel, the worker shuts down; there is no reconnection. Inside the worker no thread polls for a request or its answer: the control thread wakes the processing thread for a request and parks until the processing thread's reply unparks it, and the loading thread wakes the processing thread when its answer is ready. A request therefore takes tens of microseconds, not a poll interval. The worker refuses a request that needs its main thread, while an editor holds that thread, only when audio blocks run; a worker that starts on a loaded machine waits for the thread. A worker takes every rack index of the control protocol (0 to 63).

Native Open, Close, Focus, and Resize requests go to the worker's initial AppKit
thread through editor handles that do not own DSP. The processing thread keeps
the rack runtime while these requests run. The AppKit thread owns the top-level
`NSWindow`, attaches only its content `NSView` to the VST3 controller, pumps
events, and performs focus, resize, detach, and close. Open focuses an existing
window. The red close button defers closing until the plug-in view detaches.
Weak service handles deliver bounded visualization messages and parameter
updates and drain editor resize requests without retaining an unloaded plug-in.
The app begins Open asynchronously, then polls its reply so UI updates and
meters can continue. Open and Close have 30-second control timeouts; the audio
callback deadline does not change. State capture and batched parameter reads
(`BeginStateCapture`, `ReadStateChunk`, `ReleaseStateTransfer`, `ReadParameters`)
run on the same loading thread as the editor, so Save and scene capture never
pause the rack. VST3 permits `getState` and `getParamNormalized` there while
`process` runs. Live captures use the upper half of the transfer-ID space, so
chunk and release requests route to their owner without shared state. Loading
and state restore still use the ordinary control handoff with stopped audio.
Destructive slot replacement and shutdown route through the main-thread owner
so an attached view is removed before its controller is destroyed. The main
application never receives a plug-in view or SDK pointer. Repeated live open/close
checks passed on BlackHole for Pro-Q 4 and Archetype Nolly X; see [live validation](live-validation.md).

On Linux the same requests, threads, and ownership apply to X11. Every editor
renders on an engine-owned private X server, never the user's desktop.
`sp-supervisor::PrivateDisplay` starts `Xvfb` (from `SUPERPOSITION_XVFB` or
`PATH`) with `-displayfd`, no TCP listener, a 3840×2160 screen, and a private
MIT cookie, and restarts it on the same display number if it exits.
`ProcessSupervisor::set_display` gives helper children its `DISPLAY` and
`XAUTHORITY`, and the software-rendering variables of the Wine processes;
children never inherit the desktop's `DISPLAY`, `XAUTHORITY`, or
`WAYLAND_DISPLAY`. The server itself starts with
`__EGL_VENDOR_LIBRARY_FILENAMES=/dev/null` instead: its GLX loads Mesa's
`swrast_dri.so`, which lists its configurations from EGL on the first DRM
device, and a GPU in runtime resume held that start for seconds. With no EGL
vendor the server opens no device, starts in about 20 ms, and lists Mesa's fixed
software configurations, which the clients' software rendering uses. Before plug-ins load, the worker creates the ICCCM and EWMH
atoms a window manager would; JUCE otherwise names a property with atom 0 on a
bare server, and Xlib exits the process. The loading thread owns one top-level
window per open editor and attaches the plug-in view as `X11EmbedWindowID`.
Each pass services the editor's VST3 `IRunLoop` timers and file descriptors,
which JUCE, VSTGUI, and DPF editors need in order to draw, then handles window
events. `WM_DELETE_WINDOW` is the deferred close, as the red button is on macOS.
Each window carries `WM_NAME` and `_NET_WM_NAME` (plug-in, rack, and slot),
`_NET_WM_PID`, and `CARDINAL` `_SUPERPOSITION_RACK` and zero-based
`_SUPERPOSITION_SLOT` properties, so the window streamer can map it to its
slot. Preview pictures come from an X `GetImage` of the window.

The Windows worker owns a top-level Win32 window per open editor and attaches
the plug-in view as `kPlatformTypeHWND`. Wine maps the window to an X11 window
on the private display, titled like the Linux one, with `_NET_WM_PID` set to the
worker's PID. PE code cannot call Xlib, so the worker finds that X11 window
through Wine's `__wine_x11_whole_window` property and labels it with
`_SUPERPOSITION_RACK` and `_SUPERPOSITION_SLOT` through `sp_wine_bridge`, whose
unixlib uses the `libX11` that Wine's X11 driver already loaded. The streamer
and app therefore treat Windows and Linux editor windows alike. Windows editors
run on window messages, so the loading thread dispatches its message queue on
every pass, with or without an open editor; it also starts OLE before plug-ins
load. Preview pictures are a GDI copy of the window's client area, which
includes the plug-in's child window. Setup's "Run Windows program…" starts an
installer or licence manager (`.exe`, or `.msi` through `msiexec`) in the shared
prefix; its windows appear through the streamer like editors.

The app sees that display only through `sp-window-streamer`, which the runtime starts on it with
a socket in `$XDG_RUNTIME_DIR/superposition-<pid>/`. The streamer tracks every top-level and
popup window, captures changed regions (Composite, DAMAGE, MIT-SHM), and sends them as
zstd-compressed 64×64 tiles (`sp-window-stream` protocol: one controller, any number of
viewers), and injects a viewer's pointer, wheel, keys, and text with XTEST. If Xvfb or the
streamer dies, the runtime restarts it. The web UI has no stream viewer yet: on Linux an open
editor runs and sends its preview pictures, but its window is not visible to the operator. The
host shuts the display down with the runtime when the window closes.

Native editor parameter callbacks publish latest values into the worker's
fixed-ID atomic mirror. Its loading-thread service writes a per-slot
shared-memory sidecar with epoch, revision, and overflow counters; a separate
mapping lets that thread write while DSP retains its mapping. The app reads
sidecar snapshots off the audio thread and validates generation, slot identity,
and writable parameter IDs before changing the session model. Overflow marks
the mirror incomplete, so explicit Save remains the full-state capture path;
it does not stop audio. The sidecar does not make the entire worker lock-free: vendored
VST3 `ParameterChanges` now preallocates 4,096 queues and 8,192 points per
container. Its block-time operations use atomic, nonblocking access; capacity
or contention losses are counted in the sidecar overflow total. This bounds
the host container, not third-party plug-in code.

Protocol 7 also retains counted restart requests per slot and flag. The app
observes requests without consuming them and plans a rack-local, quiescent
replacement for component reload or I/O change. Latency changes only retune the
dry delay, because some plug-ins report one on every activation. Replacement
state capture and worker launch run off the UI and audio threads. Other flags
remain diagnostic; planned maintenance still needs live validation, including
native gestures followed by a worker crash.

The scanner is the sole owner of fresh scan-failure quarantine ingestion;
cached failures do not add another count. A quarantined plug-in is rejected
before worker launch with its name in the load error, including when it is a
later rack slot. The Setup page lists quarantined plug-ins and allows a retry for one
fingerprint without clearing other failure records.

## Remote operation

The desktop window and `--serve` drive the same host. `host::Host` (`apps/superposition/src/host/`)
owns the `SessionController` and the `ProductRuntime`, applies every operator action to the
session and the running engine together, and answers one API: `Host::call(method, params)` with
JSON params and result. Methods are named `noun.verb` (`rack.add`, `slot.setSidechain`,
`scene.recall`, `session.save`, …); `web/src/engine/hostApi.ts` types each one. One host thread
runs `Host::tick` every 25 ms (worker polls, editor results, parameter mirror, device-loss
reconnect, MIDI Learn, engine-recalled scenes, editor pictures, autosave) and serves calls in
between. `snapshot` returns the whole view with a `revision` that moves on every visible change;
`meters` returns that revision with peaks since the previous call, so a client polls `meters`
at about 30 Hz and refetches `snapshot` only when the revision moves.

- **Desktop** (no arguments): Tauri 3 + Chromium (`tauri-runtime-cef`) hosts `web/dist` and
  exposes one IPC command, `host_call(method, params)`. On exit (`RunEvent::Exit`) the host stops
  audio and the workers and drops the runtime, which ends the private editor display. A clean
  session is marked as a clean exit; unsaved changes are autosaved and offered for recovery at the
  next start.
- **`superposition --serve [--bind 127.0.0.1:PORT] [--name NAME] [--web DIR]`** runs the same
  host without a window and serves HTTP on a loopback address only (default port 48220;
  `--pair` is refused). `GET /` and other paths serve `web/dist` (or `--web DIR`,
  `SUPERPOSITION_WEB_DIR`); `GET /api/status` returns the name, rack count, dirty flag, and
  engine state; `POST /api/call` takes `{"method", "params"}` and returns the method's result
  JSON, or `422` with `{"error"}`. A call needs `Content-Type: application/json`, which a
  cross-site page cannot send without a CORS preflight (never granted), and a loopback `Host`
  header, which blocks DNS rebinding; a TLS reverse proxy must forward with a loopback `Host`.
  There is no authentication: reach the port only through SSH forwarding or such a proxy.
  SIGINT or SIGTERM stops audio and the workers before exit.
- **`superposition --connect HOST[:PORT]`** opens an unprivileged Tauri 3 + CEF window (no IPC
  capability) on `http://` for loopback hosts and `https://` otherwise, and marks it with
  `window.__SUPERPOSITION_TRANSPORT__ = "http"`. The served UI then calls that engine's
  `POST /api/call` on its own origin, so it operates the served session exactly as the desktop
  window operates a local one. A browser on the same origin works the same way.

On macOS, `editor.open` opens a plug-in editor as a native window of its worker on the machine
that runs the engine; a remote client sees only that the editor is open. The API reports when each
editor picture was taken (`previewCapturedAtMs`) but does not serve the picture.

### macOS editor streaming

Not active since the web UI replaced the egui UI: `--serve` no longer opens the editor stream
socket, because no web viewer consumes it yet. The worker side and protocol below remain for that
viewer.

On macOS, editors are native windows of their workers. The local app does not stream them. The
served engine (`--serve`) also streamed them to remote clients, with the same `sp-window-stream`
protocol as on Linux:

- **Transport.** The engine listens on `$TMPDIR/superposition-<pid>/editors.sock` (mode 0600)
  and gives each worker the path in `SUPERPOSITION_EDITOR_STREAM`. The worker connects to it and
  serves the session for its own windows (`WindowSource`). The app speaks first, as it does to
  the Linux streamer. Each worker is one connection, and the UI sends input to the connection
  that owns the window. The window ID is the `AppKit` window number, which is unique across
  processes. The title, rack, and slot are the same as on Linux.
- **When.** The UI greets the workers only while a remote client is connected. When the last
  client leaves, the UI closes the connections; each worker stops its pictures, connects again
  at once, and waits. (After a failed connection, or one on which the app said no hello, it
  waits 1 s first.) A Mac with no remote client therefore pictures nothing.
- **Capture.** While greeted, the worker's loading thread asks the window server for screenshots
  of each open editor window (`SCScreenshotManager`, with a filter of the window from the
  current process's shareable content, macOS 14.4: no Screen Recording permission, no prompt),
  at one pixel per point, as BGRA in sRGB. Up to two screenshots of a window are on their way at
  a time (one takes about 20 ms for 1200 × 750 points), at most one starts each 20 ms while the
  pictures change or input comes, and one each 100 ms after 1 s without either. Each new picture
  goes to the stream thread as soon as it has written the previous ones; the window list holds
  each open window once it has had a picture. A capture stream (`SCStream`) does not serve: for
  a window that is not ordered in, its frames are "suspended" and have no image. When the window
  server gives no picture, the content view draws itself into a bitmap inside the worker process
  (`cacheDisplayInRect:toBitmapImageRep:`), at most 30 times a second. The stream thread
  compares each picture with the last one and sends only the 64×64 tiles that changed.
- **Input.** The controller's input comes back on the same connection. The worker turns it into
  `NSEvent`s (scroll events go through `CGEvent`) and gives them to its own window with
  `-[NSWindow sendEvent:]`. This needs no Accessibility permission, and the Mac's pointer does
  not move. X keysyms become Mac key codes and characters; `Super` is Command, and the UI sends
  a Mac client's Command key as `Super`. Pressing a button counts double and triple clicks, and
  moving with a held button is a drag.
- **Local use.** The native windows stay open on the Mac's display and work as before.

Known limits:

- When the window server gives no picture, views that draw with Metal or OpenGL layers
  (`CAMetalLayer`) can picture blank, because the view cache does not include those layers.
- Menus and other pop-up windows that a plug-in opens are not streamed. They show only on the
  Mac's display.
- The stream has one pixel per point, so on a Retina Mac it is half the native resolution.
- The Back and Forward mouse buttons are refused. Windows report position 0, 0.
- Code that reads hardware state instead of the event (for example
  `+[NSEvent pressedMouseButtons]`), and hover effects from tracking areas, may not react to
  injected events.
- This path is type-checked for macOS from Linux, and its platform-neutral parts are tested on
  Linux. It is not yet verified on a Mac.

## Rack lanes (shared with Lambda)

`sp-rack-lane` holds one rack lane, so that Superposition and Lambda drive the same code:

- `RackLane`: the worker's two stable banks, the `RackGate`, the one live ticket, the accepted wet output, and the bank handoff for worker replacement (`RackRecoverySignal`). Its real-time calls are `begin_block`, `publish` (write and publish a request, with an optional read deadline), `wake` (one non-blocking futex wake), `poll` (one completion check), `expire` (a request still awaiting at the read deadline is a hard miss), `consume` (`poll` then `expire`), and `end_block`. None allocates, locks, or blocks.
- `LaneFader`: the latency-matched dry delay and the fades. Wet output returns after three valid blocks in a row; fallback is the dry input delayed by the lane's latency, or silence above `MAX_DRY_DELAY_FRAMES`.

The crate depends only on `sp-shared-memory` and `sp-shared-memory-os`; `cargo xtask doctor` fails if it reaches `sp-engine`, `sp-model`, or `sp-supervisor`. Its users:

- `RackSharedMemoryDispatcher` (`sp-audio-io`) drives one `RackLane` per loaded rack from the audio callback: same-block racks publish, one observation pass polls every live lane until the block deadline and expires the rest, then pipelined racks publish. Requests carry no read deadline (offset zero).
- `RealtimeRackMixer` (`sp-engine`) keeps one `LaneFader` per rack position. `sp-engine` re-exports the gate types and fader constants.
- Lambda's rack-insert task (planned, P2 of the Lambda PC plan) drives one `RackLane` and `LaneFader` per rack from its DSP pool: it reads the previous block's result in its layer, publishes this block's input with the next block start as the read deadline, and the thread that completes the layer barrier wakes the worker.
- `sp-lane-adapter` (`tools/lane-adapter`) is a minimal host of that shape. Its tests cover mono and stereo racks at 12–128 frames, first- and last-layer windows (a wall-clock test, run by hand on an idle machine), a hung worker replaced on its other bank, and a later segment that fails and is replaced. Its echo worker serves banks like `sp-plugin-worker` without VST3, on a thread, as a Linux process, or as a Windows process under Wine.

`cargo xtask lane-soak` builds the echo workers (Linux and Windows) and the Wine bridge, then runs `sp-lane-soak`: racks of one kind (`--racks native|wine|mixed`) at one block size, read at the start of each block and published at their layer's placement, so each rack has exactly its window (one block in the first layer, `1 − --budget` in the last, plus `--ladder` windows). A supervisor thread replaces failed workers. The JSON report gives, per rack, deadline misses, late completions, worker and segment replacements, the p50/p99/p99.99/maximum claim-to-completion and publish-to-completion ticks from the bank, and the smallest window whose rack stayed clean. For example:

```sh
nix develop -c cargo xtask lane-soak --frames 32 --racks mixed --duration 8h \
    --load-threads 4 --ladder 0.1,0.2,0.4 --out lane-32-mixed.json
```

The processing thread's real-time policy accepts 12-, 24-, 32-, 64-, 128-, and 256-frame blocks.

### VST3 crate licences

Checked on 5 November 2026 for use by a private product (Lambda):

- `vst3` 0.3.0 (crates.io): `MIT OR Apache-2.0`. Since 0.3.0 the crate ships bindings generated from the VST 3 SDK headers (SDK 3.8, which Steinberg released under the MIT licence in October 2025), so a build needs no SDK copy.
- `vst3-host` 0.9.0 (`third-party/vst3-host`, patched): MIT, © 2026 Helge Sverre; see its `SUPERPOSITION.md`.

Both allow use in a closed-source product if the copyright and licence notices ship with it. The "VST" name and logo are Steinberg trademarks with their own usage terms; a product that shows them must follow those.

## Package direction and VST3 boundary

`sp-model` defines durable domain types. `sp-protocol` defines versioned wire records. `sp-shared-memory` owns safe fixed-layout and slot primitives, while `sp-shared-memory-os` owns the platform mapping, clock, wake, and scheduling FFI (macOS, Linux, and Windows under Wine). `sp-rack-lane` owns one rack lane (bank pair, gate, ticket, dry delay, and fades; see [rack lanes](#rack-lanes-shared-with-lambda)). `sp-engine` owns graph and mixing foundations. `sp-audio-io` contains platform-neutral endpoint types, callback contracts, the product renderer, and the rack dispatcher; `sp-audio-io-macos` owns the direct AUHAL implementation and `sp-audio-io-linux` the JACK implementation. `sp-supervisor`, `sp-session`, `sp-midi`, and the `web/` operator UI remain outside the callback dependency path.

Bundle discovery and scanning are platform-specific. macOS searches the
system and user `Library/Audio/Plug-Ins/VST3` folders and reads the bundle's
Mach-O header. Linux searches each absolute folder in `VST3_PATH`, then
`~/.vst3`, `/usr/lib/vst3`, and `/usr/local/lib/vst3`, and reads the ELF header
of the shared object in `Contents/<arch>-linux`. A bundle is supported when it
holds code for the running architecture; `vst3-host` loads the binary from the
architecture folder that matches the running target.

On Linux with Wine, the scanner also searches the prefix's
`drive_c/Program Files/Common Files/VST3` and each absolute folder in
`SUPERPOSITION_WINDOWS_VST3_PATH`, for bundle folders and single-file `.vst3`
DLLs. The Windows scanner runs each one under Wine with `Z:` paths, the private
display, and a 30-second deadline, and reads the PE header of the DLL in
`Contents/<arch>-win`. Timeouts and crashes count toward quarantine exactly as
for native scans. The catalog records each plug-in's platform (`native` or
`windows`; catalogs written before this field read as native).

`sp-vst3` is the sole VST3 adapter boundary. Its SDK feature is enabled by `sp-plugin-worker` and `sp-plugin-scanner` only. The main app and `sp-engine` must not transitively reach `sp-vst3`, `vst3`, or `vst3-host`; direct dependency edges remain limited to the helper/adapter chain. No app, engine, model, protocol, session, or UI type may expose VST3 SDK types. `cargo xtask doctor` verifies that dependency rule from Cargo metadata. The scanner and worker helper capabilities are partial foundations, not a general VST3 compatibility assertion.

See [ADR 0001](adr/0001-rack-topology.md), [ADR 0002](adr/0002-worker-per-rack-gate.md), [ADR 0003](adr/0003-fixed-shared-memory.md), [ADR 0004](adr/0004-vst3-adapter.md), [ADR 0007](adr/0007-no-general-pdc-or-splits.md), and [ADR 0010](adr/0010-direct-auhal-backend.md).
