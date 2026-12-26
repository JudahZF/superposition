# Hardware verification checklist

Use a dedicated Apple Silicon host with a fixed 48 kHz stereo route (for example BlackHole), or a Linux host with a chosen JACK audio interface (none chosen yet).

- Route a physical or virtual loopback, retain the emitted stimulus and captured f32le stream plus provenance, then run `cargo xtask loopback --stimulus <file> --capture <file>`.
- Trigger each fault transition on attached hardware, capture the resulting audio, and run `cargo xtask click-test --fault <name> --capture <file>`.
- MIDI timing (no command grades this): with a real MIDI source attached to a live CoreMIDI port, record at least 100 sent/received timestamp pairs on one monotonic clock, none received before it was sent. Report count, min, mean, p50, p95, p99, and max latency. No latency limit is set yet.
- Soak (no command grades this): keep a supervised session running on attached hardware for at least 8 hours, with operator acknowledgement. Every host and worker process must stay up, there must be zero unexpected faults, and no process's resident memory may grow more than 5% from its sample after warm-up to the end.
- Complete separate visual and accessibility JSON records using the schema. Reviewers must attach the required screenshots/recordings and mark every check explicitly.

Any unavailable device, absent capture, missing operator review, malformed artifact, or failed check is a failed verification. A qualified subcommand is evidence validation only; it does not certify the product.
