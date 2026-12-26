# Verification artifact schema

All evidence is UTF-8 JSON unless noted. Unknown fields are retained for provenance but do not satisfy a required field. No artifact can set product certification; generated reports always contain `certified: false`.

## Captured audio

`loopback` and `click-test` accept a headerless mono `f32le` stream supplied by the capture operator. For a multichannel capture, the operator must extract one documented channel before invoking the command. The operator records channel mapping, sample rate, capture device, stimulus hash, and start/end wall-clock time alongside the binary capture. Loopback also requires the exact emitted stimulus as `f32le`; its stimulus must be 1–4,096 samples. The command writes capture/stimulus lengths, best lag in samples, and normalized correlation. Click analysis writes sample count, peak adjacent-sample derivative, RMS derivative, and the supplied threshold.

## Manual visual and accessibility evidence

Store a separate JSON record per review with `schema_version: 1`, `review_type` (`visual` or `accessibility`), `build_identifier`, `operator`, `started_at`, `completed_at`, `environment`, `checks`, and `verdict`. Each check has `id`, `result` (`pass` or `fail`), `evidence_path`, and `notes`; `verdict` is `pass` only when every required check passes. Required visual checks cover 1x/2x captures of the overview and the rack view, every state label, and the fault banner. Required accessibility checks cover keyboard traversal, visible focus, VoiceOver labels/roles/values, dynamic state announcements, and reduced-motion behavior. Missing records or a non-pass verdict are incomplete evidence, never an implicit pass.
