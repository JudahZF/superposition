# Local host integration patch

This directory contains part of the runtime source of the MIT-licensed
`vst3-host` 0.9.0 crate from crates.io. The upstream license is retained; the
README is in the [upstream repository](https://github.com/HelgeSverre/rust-vst3-host/).
The root workspace uses this copy through `[patch.crates-io]`; the global Cargo
registry cache is not modified.

Upstream source commit: `ed054908cfe057694d8cf037d0c39dfb5eb4c2ca`.
Original crate archive SHA-256:
`6ec579d54bd13b83c60c1fd8bb756cf234e36ccbfb4833ff756b417e64db7fea`.

Local changes:

- A main-thread service handle lets the worker deliver foreground VST3 Data
  Exchange blocks while its audio thread retains the processor. Each pump is
  bounded and does not copy payloads into the optional snapshot stream.
- Weak service handles become inert during plug-in shutdown. Queue leases keep
  payloads alive across reentrant controller callbacks, and shutdown drains
  background work before releasing the controller.
- A bounded connection-message bridge snapshots host-created `IMessage` IDs and
  typed attributes at `notify`, then delivers reconstructed messages on the
  main thread. Four reusable 256 KiB packets per connection direction limit
  memory. The audio thread does not wait for message or attribute locks; lock
  contention, unsupported plug-in-owned messages, oversize data, and a full
  queue return failure. The host's existing attribute setters still allocate.
- Read-only counters distinguish queued, delivered, rejected, and dropped
  messages. Message IDs and payloads are not logged.
- A bounded controller-sync queue forwards processor output parameters and
  deferred host/MIDI values on the loading thread, up to 128 values per pump.
  The existing host-observer stream remains independent. The extra controller
  reference is released before termination; restore discards stale queued values.
- Weak main-thread resize access removes resize polling and its scheduling
  demotion from the audio worker. Pending geometry is cleared across editor
  close/open.
- A weak, loading-thread-only native editor handle owns view operations while
  the worker retains the processor. Editor state is separate from mutable DSP
  state; teardown invalidates the handle and detaches the view before controller
  termination. An in-flight editor call retains the module until it finishes.
- Each module loads once per process and stays loaded. `GetPluginFactory` is
  called once and the first factory reference is kept; `bundleExit` is not
  called. A scan loads a bundle three times, and TICK and the Waves shells
  crashed on reload. Unloading the shared executable for one instance could
  also unmap another instance's code.
- A Plugin Compatibility Class that fails to instantiate or declines
  `getCompatibilityJSON` counts as no compatibility entries, as in the SDK's
  moduleinfo tool. TICK 0.6.0 returns `kResultFalse` there.
- Windows and Linux bundles resolve the binary in the `Contents/` architecture
  folder that matches the running target (`x86_64-linux`, `x86_64-win`, and so
  on), preferring the binary named after the bundle. Upstream took the first
  folder that existed and checked ARM64 before x86_64, so a multi-architecture
  bundle loaded the wrong binary or failed.
- Linux `ModuleEntry` receives the module's `dlopen` handle, as the SDK's
  `linuxmain.cpp` expects. Upstream called it with no argument; VSTGUI finds its
  resources from that handle.
- `MainThreadEditorHandle::parameter_ids` lists controller parameter IDs on the
  loading thread, so batched live reads can reject unknown IDs.
- `MainThreadEditorHandle::service_run_loop` services the Linux `IRunLoop`
  timers and file descriptors an open editor registered, on the loading thread,
  while the worker's audio thread keeps the processor.
- `Plugin::process_planar` processes borrowed planes without `AudioBuffers`,
  output metering or the audio callback. Each block clears only the frames it
  processes. An empty event list is read without its lock: an atomic length,
  stored under the lock, mirrors the list.

The installed Pro-Q 4 controller does not expose `IDataExchangeReceiver` in the
offline check. A live editor check observed 412 off-thread connection messages
previously dropped by the proxy. The user's 20:47:55 recording now confirms
moving spectrum and active native meters. Separate 30-second checks at 32 and
64 frames passed without audio deadline misses or recovery. All 1,812/1,941
queued messages were accepted respectively; each run recorded seven queue-full
message drops. This does not certify arbitrary plug-ins or sustained timing.

Removed from the upstream source, because Superposition never calls it. Remove it
again after a rebase:

- Whole files: `README.md`, `src/process_isolation.rs`,
  `src/internal/isolated_plugin_impl.rs`, `src/bin/` (`vst3-host-helper.rs`,
  `vst3-host-probe.rs`), `src/playback.rs`, `src/realtime.rs`, `src/transport.rs`,
  `src/window.rs`, `src/embed.rs`, `src/simple.rs`, `src/midi_input.rs`, and
  `src/backends/`.
- `src/host.rs`: `discover_plugins_safe`, `probe_plugin`, `ProbeResult`,
  `load_plugin_isolated`, `clamp_output_channels`, the isolation, helper,
  recovery and probe-timeout fields and builder options, and the `cpal-backend`
  `impl` block (`play`, `play_with_input`, `play_realtime`).
- `src/audio.rs`: `PeakMeter`, `RmsWindow`, `AudioStream`, `AudioBackend`,
  `write_wav`, `read_wav`, `InputSource`, `SignalSource`, and their tests.
- `src/discovery.rs`: `DEFAULT_PROBE_TIMEOUT` and the crash-resistant discovery
  section, from `SafeDiscoverySkip` to `discover_plugins_safe`.
- `src/error.rs`: `PluginCrashed`, `PluginTimeout`, `AudioBackendError`,
  `ProcessError`, and `IoError`.
- `src/lib.rs`: the modules, re-exports and prelude entries for all of these.
- `src/plugin.rs`: the crate-private `Plugin::queue_processor_parameter_at`.
- `src/plugin.rs` and `src/audio.rs`: the two `serde(with = ...)` attributes that
  name codecs in `process_isolation.rs`.
- `Cargo.toml`: the `readme` key, `[features]`, both `[[bin]]` entries, all
  dev-dependencies, and the `cpal`, `egui`, `midir`, `raw-window-handle`, `rtrb`,
  `xcb`, `winapi`, `objc2`, `objc2-app-kit` and `objc2-foundation` dependencies.

Focused tests (no audio device or native window):

```sh
cargo test --manifest-path third-party/vst3-host/Cargo.toml \
  --no-default-features --lib internal::data_exchange::tests
cargo test --manifest-path third-party/vst3-host/Cargo.toml \
  --no-default-features --lib connection_proxy_tests
cargo test --manifest-path third-party/vst3-host/Cargo.toml \
  --no-default-features --lib main_thread_editor_tests
# Windows and Linux only:
cargo test --manifest-path third-party/vst3-host/Cargo.toml \
  --no-default-features --lib architecture_folder_tests
```

Replace this local patch with an upstream release when an equivalent safe
main-thread service API is available. Keep the runtime and its license together.
