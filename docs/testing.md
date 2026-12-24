# Testing strategy

Testing is organized around failure containment and deadline behavior rather than only functional output. Static verification can demonstrate contracts and dependency boundaries; it cannot certify the device-attached timing gates.

## Layers

1. **Model and protocol:** unit/property tests for versioning, bounds, parser rejection, stable IDs, parameter-scene semantics, encode/decode compatibility, and slot ownership/generation transitions.
2. **Shared memory:** deterministic tests for layout validation, publication ordering, slot ownership, sequence rollover, full/empty queues, and stale-result rejection.
3. **Engine and gate:** simulated workers that are prompt, late, crashed, malformed, silent, or restart repeatedly. Assert that an affected rack uses fallback while unrelated racks continue.
4. **Adapter and helper:** VST3 fixtures for discovery, bus negotiation, automation, MIDI, state bounds, and editor lifecycle. Run scanning and hostile fixtures outside the host process.
5. **Live hardware:** Apple Silicon runs of the headless host with the direct AUHAL callback active, recording deadline and fallback counters. See [live validation](live-validation.md).

## Static verification

The standard static verification set is:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo nextest run --workspace --all-features
cargo deny check
```

`cargo xtask doctor` reports whether the workspace is ready to run those checks. Its implementation-readiness result is intentionally separate from hardware certification. `deny.toml` holds the ignored advisories, each with its reason.

Hosted macOS CI runs the static checks natively on Apple Silicon. It does not run live audio, loopback, external MIDI, or a soak.

## Real-time checks

Test builds include callback instrumentation that records queue overflow, slot misses, callback classifications, and diagnostic handoff. Instrumentation must not itself hide misses. Stress reports need percentile and worst-case duration, misses per rack, recovery outcome, and environment details.

The C AUHAL shim validates each fixed-size interleaved buffer before it enters Rust, rejects reentrancy without waiting, and requires callback retirement before the renderer is dropped. Unit tests exercise invalid callback shapes, coherent telemetry, callback retirement, failed teardown ownership, and rejected reentrancy. The detailed unsafe/FFI rules are in [real-time safety](realtime-safety.md).

## Wall-clock tests

A test that asserts on real elapsed time (a deadline met, a window reached, no misses while blocks run on the clock) measures the machine, not only the code. Hosted CI runners and busy workstations stall threads for milliseconds. Mark such a test `#[ignore = "wall-clock: ..."]` and run it with `--ignored` on an idle machine; take timing evidence from `cargo xtask lane-soak` or the live gates. Do not widen tolerances or change production timing code to make one pass on CI.

The default suite stays deterministic: a test waits for the event it checks, such as a worker's completion, instead of a time.

## Fixtures and regression policy

Keep minimal legal fixtures and generated protocol/session corpus inputs under source control; store third-party plug-ins only when their license permits redistribution. Every fixed incident should add the smallest deterministic regression at the layer where the contract was violated. Fuzzing targets parsers and protocol decoders, never production audio callbacks.

No test result grants broad plug-in compatibility. VST3 SDK samples and installed plug-ins run through scanner/worker helpers only. The main app and engine remain outside every `sp-vst3`, `vst3`, and `vst3-host` dependency path, which `cargo xtask doctor` checks from Cargo metadata.

## Windows plug-ins under Wine

These Linux tests need the dev shell's Wine and Xvfb, the Windows helpers (`cargo xtask windows-helpers`), and a Windows VST3 bundle. Each creates its own prefix under `target/tmp` and deletes it afterwards.

```sh
SUPERPOSITION_TEST_WINDOWS_VST3="/path/to/Plugin.vst3" \
  cargo test -p sp-plugin-worker --test wine_worker_e2e -- --ignored --nocapture
SUPERPOSITION_HELPERS_DIR="$PWD/target/debug" SUPERPOSITION_TEST_WINDOWS_VST3="/path/to/Plugin.vst3" \
  cargo test -p superposition wine_tests -- --ignored
```

The first scans the bundle with the Windows scanner under Wine, launches the Windows worker through the supervisor, runs 400 pipelined blocks at 128 frames and 48 kHz (it fails on any deadline miss and prints round-trip percentiles), pictures the editor on a private Xvfb, checks the editor's X11 labels, and shuts the worker down. The second runs the app's own path: scan, catalog platform, Wine worker launch for a Windows rack, the pipelined lane at audio start, and a restart at 96 kHz. `cargo xtask wine-check` times the bridge's futex round trips without a plug-in.

## Hardware verification commands

These commands are evidence gates, not success-reporting scaffolds.

The product AUHAL path is duplex. The `loopback` qualification command still requires externally captured `--capture` and emitted `--stimulus` f32le evidence so its latency claim is based on an independently observed physical or virtual loop; missing capture fails. `click-test --capture <f32le>` measures maximum and RMS adjacent-sample derivative from captured audio only.

Both reports record `certified: false`; no command certifies the product. Missing captures and malformed artifacts return a non-zero result. Artifact field definitions are in [artifact schema](qualification/artifact-schema.md). The [checklist](qualification/checklist.md) lists every hardware measurement, including MIDI timing and the long soak, which no command grades.

## Web UI

`pnpm --dir web run check` type-checks, tests, and builds the web UI. `web/src/superposition.test.tsx` checks the main foreground/background pairings against WCAG AA. Keyboard, VoiceOver, and 1x/2x Retina passes still need the running app.
