import * as React from "react";
import { RefreshCw, RotateCcw, Trash2 } from "lucide-react";
import {
  Button,
  SegmentedControl,
  SegmentedControlItem,
  StateDot,
} from "@/components/ui/primitives";
import type { TunnelStatus } from "@/engine/hostApi";
import { useSpState, useSpStore } from "@/engine/store";
import type { SetupTab } from "@/engine/types";
import { cn } from "@/lib/utils";

function TunnelSection({
  tunnel,
  engineOnline,
  disabled,
}: {
  tunnel: TunnelStatus;
  engineOnline: boolean;
  disabled: boolean;
}) {
  const store = useSpStore();
  const [name, setName] = React.useState(tunnel.settings.name);
  const [pathA, setPathA] = React.useState(tunnel.settings.pathA);
  const [pathB, setPathB] = React.useState(tunnel.settings.pathB);
  const [channels, setChannels] = React.useState(tunnel.settings.channels);
  const [busy, setBusy] = React.useState(false);

  const running = tunnel.deviceId !== null;

  const start = async () => {
    setBusy(true);
    await store.startTunnel({ name, pathA, pathB, channels });
    setBusy(false);
  };

  const stop = async () => {
    setBusy(true);
    await store.stopTunnel();
    setBusy(false);
  };

  return (
    <div className="rounded-[10px] border border-hairline bg-surface p-4 flex flex-col gap-3">
      <div className="flex items-center justify-between gap-2">
        <div>
          <h2 className="text-[13px] font-semibold text-ink">Tunnel Network Audio</h2>
          <p className="text-[11px] text-ink-dim">
            {running
              ? `${tunnel.deviceId} · ${tunnel.ptpLocked ? "PTP locked" : "Waiting for PTP"}` +
                (tunnel.sampleRateHz ? ` · ${tunnel.sampleRateHz} Hz` : "") +
                (tunnel.addedLatencyFrames !== null
                  ? ` · +${tunnel.addedLatencyFrames} frames`
                  : "")
              : "Stopped"}
          </p>
        </div>
        <Button
          size="sm"
          variant={running ? "outline" : "primary"}
          disabled={disabled || engineOnline || busy}
          onClick={() => void (running ? stop() : start())}
        >
          {running ? "Stop Tunnel" : "Start Tunnel"}
        </Button>
      </div>

      <div className="grid grid-cols-2 gap-2 text-[11px]">
        <label className="flex flex-col gap-1 text-ink-dim">
          <span>Device name</span>
          <input
            type="text"
            disabled={running || disabled}
            value={name}
            onChange={(e) => setName(e.target.value)}
            className="h-7 rounded-[5px] border border-hairline bg-base px-2 text-[12px] text-ink disabled:opacity-50"
          />
        </label>
        <label className="flex flex-col gap-1 text-ink-dim">
          <span>Channels (1–64)</span>
          <input
            type="number"
            min={1}
            max={64}
            disabled={running || disabled}
            value={channels}
            onChange={(e) => setChannels(Number(e.target.value))}
            className="h-7 rounded-[5px] border border-hairline bg-base px-2 font-mono text-[12px] text-ink disabled:opacity-50"
          />
        </label>
        <label className="flex flex-col gap-1 text-ink-dim">
          <span>Path A (address/prefix)</span>
          <input
            type="text"
            placeholder="10.0.0.20/24"
            disabled={running || disabled}
            value={pathA}
            onChange={(e) => setPathA(e.target.value)}
            className="h-7 rounded-[5px] border border-hairline bg-base px-2 font-mono text-[12px] text-ink disabled:opacity-50"
          />
        </label>
        <label className="flex flex-col gap-1 text-ink-dim">
          <span>Path B (optional)</span>
          <input
            type="text"
            placeholder="optional"
            disabled={running || disabled}
            value={pathB}
            onChange={(e) => setPathB(e.target.value)}
            className="h-7 rounded-[5px] border border-hairline bg-base px-2 font-mono text-[12px] text-ink disabled:opacity-50"
          />
        </label>
      </div>
    </div>
  );
}

export function SetupView() {
  const store = useSpStore();
  const syncState = useSpState((s) => s.syncState);
  const mode = useSpState((s) => s.mode);
  const snapshot = useSpState((s) => s.snapshot);
  const setupTab = useSpState((s) => s.setupTab);
  const scanning = useSpState((s) => s.scanning);

  const [winPath, setWinPath] = React.useState("");

  if (!snapshot) {
    return (
      <div className="flex-1 flex items-center justify-center text-[13px] text-ink-dim">
        {syncState === "error" ? "Host unavailable." : "Loading session from host…"}
      </div>
    );
  }

  const { engine, audio, midi, plugins, racks, diagnostics, tunnel } = snapshot;
  const engineOnline = engine.state === "online";
  const disabled = syncState !== "ready" || mode === "demo";

  const handleOutputChange = (outputId: string) => {
    if (!outputId) return;
    void store.setAudioDevices(outputId, audio.selectedInputId);
  };

  const handleInputChange = (inputId: string) => {
    const outId = audio.selectedOutputId ?? audio.outputs[0]?.id;
    if (!outId) return;
    void store.setAudioDevices(outId, inputId || null);
  };

  return (
    <div data-testid="sp-setup" className="flex-1 min-h-0 px-3 pt-2 flex flex-col gap-3 overflow-hidden">
      <div className="flex items-center justify-between shrink-0">
        <SegmentedControl
          aria-label="Setup sections"
          value={setupTab}
          onValueChange={(v) => store.setSetupTab(v as SetupTab)}
        >
          <SegmentedControlItem value="audio">Audio</SegmentedControlItem>
          <SegmentedControlItem value="midi">MIDI</SegmentedControlItem>
          <SegmentedControlItem value="plugins">Plug-ins</SegmentedControlItem>
          <SegmentedControlItem value="diagnostics">Diagnostics</SegmentedControlItem>
        </SegmentedControl>
        <Button size="md" variant="outline" onClick={() => store.setScreen("overview")}>
          Done
        </Button>
      </div>

      <div className="flex-1 min-h-0 overflow-y-auto pb-2">
        {/* AUDIO TAB */}
        {setupTab === "audio" && (
          <div className="max-w-[640px] flex flex-col gap-3">
            <div className="rounded-[10px] border border-hairline bg-surface p-4 flex flex-col gap-3">
              <div className="flex items-center justify-between">
                <h2 className="text-[13px] font-semibold text-ink">Audio Devices & Format</h2>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={disabled || engineOnline}
                  onClick={() => void store.refreshAudioDevices()}
                >
                  <RefreshCw className="w-3 h-3" />
                  <span>Refresh devices</span>
                </Button>
              </div>

              {engineOnline && (
                <div className="px-2.5 py-1.5 rounded-[6px] border border-hairline bg-base text-[11px] text-ink-dim">
                  Stop the audio engine in the top bar to change devices, buffer size, or sample rate.
                </div>
              )}

              {audio.savedOutputMissing && (
                <div className="px-2.5 py-1.5 rounded-[6px] border border-warn bg-warn-tint text-[11px] text-warn">
                  Saved output device &ldquo;{audio.savedOutputMissing}&rdquo; is not connected.
                </div>
              )}

              <div className="grid grid-cols-2 gap-3 text-[11px]">
                <label className="flex flex-col gap-1 text-ink-dim">
                  <span>Output device</span>
                  <select
                    aria-label="Audio output device"
                    disabled={disabled || engineOnline || audio.outputs.length === 0}
                    value={audio.selectedOutputId ?? ""}
                    onChange={(e) => handleOutputChange(e.target.value)}
                    className="h-8 rounded-[6px] border border-hairline bg-base px-2 text-[12px] text-ink disabled:opacity-50"
                  >
                    {audio.outputs.length === 0 && <option value="">No output devices found</option>}
                    {audio.outputs.map((d) => (
                      <option key={d.id} value={d.id}>
                        {d.name} ({d.channels} ch)
                      </option>
                    ))}
                  </select>
                </label>

                <label className="flex flex-col gap-1 text-ink-dim">
                  <span>Input device</span>
                  <select
                    aria-label="Audio input device"
                    disabled={disabled || engineOnline || !audio.selectedOutputId}
                    value={audio.selectedInputId ?? ""}
                    onChange={(e) => handleInputChange(e.target.value)}
                    className="h-8 rounded-[6px] border border-hairline bg-base px-2 text-[12px] text-ink disabled:opacity-50"
                  >
                    <option value="">None (output only)</option>
                    {audio.inputs.map((d) => (
                      <option key={d.id} value={d.id}>
                        {d.name} ({d.channels} ch)
                      </option>
                    ))}
                  </select>
                </label>
              </div>

              <div className="grid grid-cols-2 gap-3">
                <div className="flex flex-col gap-1.5">
                  <span className="text-[11px] text-ink-dim">Buffer size (frames)</span>
                  <div className="flex flex-wrap gap-1.5">
                    {(audio.bufferChoices.length > 0 ? audio.bufferChoices : [engine.bufferFrames]).map(
                      (frames) => {
                        const active = engine.bufferFrames === frames;
                        return (
                          <button
                            key={frames}
                            type="button"
                            disabled={disabled || engineOnline || audio.bufferChoices.length === 0}
                            onClick={() => void store.setBufferFrames(frames)}
                            className={cn(
                              "h-7 px-2.5 rounded-[5px] border font-mono text-[11px] cursor-pointer disabled:opacity-50",
                              active
                                ? "bg-accent border-accent text-accent-ink font-semibold"
                                : "bg-base border-hairline text-ink hover:bg-hover-fill"
                            )}
                          >
                            {frames}
                          </button>
                        );
                      }
                    )}
                  </div>
                </div>

                <div className="flex flex-col gap-1.5">
                  <span className="text-[11px] text-ink-dim">Sample rate</span>
                  <div className="flex flex-wrap gap-1.5">
                    {audio.sampleRateChoices.map((rate) => {
                      const active = engine.sampleRateHz === rate;
                      return (
                        <button
                          key={rate}
                          type="button"
                          disabled={disabled || engineOnline}
                          onClick={() => void store.setSampleRate(rate)}
                          className={cn(
                            "h-7 px-2.5 rounded-[5px] border font-mono text-[11px] cursor-pointer disabled:opacity-50",
                            active
                              ? "bg-accent border-accent text-accent-ink font-semibold"
                              : "bg-base border-hairline text-ink hover:bg-hover-fill"
                          )}
                        >
                          {rate / 1000} kHz
                        </button>
                      );
                    })}
                  </div>
                </div>
              </div>

              <div className="pt-2 border-t border-hairline flex items-center justify-between font-mono text-[11px] text-ink-dim">
                <span>
                  Format: {engine.sampleRateHz} Hz · {engine.bufferFrames} frames
                </span>
                <span>One-buffer latency: {engine.bufferLatencyMs.toFixed(2)} ms</span>
              </div>
            </div>

            {tunnel !== null && (
              <TunnelSection tunnel={tunnel} engineOnline={engineOnline} disabled={disabled} />
            )}
          </div>
        )}

        {/* MIDI TAB */}
        {setupTab === "midi" && (
          <div className="max-w-[640px] flex flex-col gap-3">
            <div className="rounded-[10px] border border-hairline bg-surface p-4 flex flex-col gap-3">
              <div className="flex items-center justify-between">
                <h2 className="text-[13px] font-semibold text-ink">MIDI Input & Learn</h2>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={disabled}
                  onClick={() => void store.refreshMidiPorts()}
                >
                  <RefreshCw className="w-3 h-3" />
                  <span>Refresh ports</span>
                </Button>
              </div>

              <label className="flex flex-col gap-1 text-[11px] text-ink-dim">
                <span>MIDI input port</span>
                <select
                  aria-label="MIDI input port"
                  disabled={disabled}
                  value={midi.selectedPortId ?? ""}
                  onChange={(e) => void store.setMidiPort(e.target.value || null)}
                  className="h-8 rounded-[6px] border border-hairline bg-base px-2 text-[12px] text-ink disabled:opacity-50"
                >
                  <option value="">None</option>
                  {midi.ports.map((port) => (
                    <option key={port.id} value={port.id}>
                      {port.name}
                    </option>
                  ))}
                </select>
              </label>

              <div className="rounded-[8px] border border-hairline bg-base p-3 flex items-center justify-between gap-3">
                <div className="min-w-0">
                  <div className="text-[12px] font-medium text-ink">
                    {midi.learnArmed ? "MIDI Learn Armed" : "MIDI CC Learn"}
                  </div>
                  <div className="text-[11px] text-ink-dim mt-0.5">
                    {midi.learnArmed
                      ? midi.learnTarget
                        ? `Target: ${midi.learnTarget} — move a MIDI CC to bind.`
                        : "Touch a parameter in a plug-in editor, then move one MIDI CC."
                      : "Start the engine with a MIDI port selected, then arm learn to bind a CC."}
                  </div>
                </div>
                <Button
                  size="sm"
                  variant={midi.learnArmed ? "warn" : "primary"}
                  disabled={disabled}
                  onClick={() =>
                    void (midi.learnArmed ? store.cancelMidiLearn() : store.armMidiLearn())
                  }
                >
                  {midi.learnArmed ? "Cancel learn" : "Arm learn"}
                </Button>
              </div>
            </div>

            <div className="rounded-[10px] border border-hairline bg-surface p-4 flex flex-col gap-2">
              <h2 className="text-[13px] font-semibold text-ink">
                MIDI Mappings ({midi.mappings.length})
              </h2>
              {midi.mappings.length === 0 ? (
                <span className="text-[12px] text-ink-dim">No MIDI CC mappings configured.</span>
              ) : (
                <div className="flex flex-col gap-1">
                  {midi.mappings.map((m) => (
                    <div
                      key={m.id}
                      className="h-8 px-2.5 rounded-[6px] border border-hairline bg-base flex items-center justify-between gap-2 text-[12px]"
                    >
                      <span className="font-mono text-[11px] text-info shrink-0">
                        Ch {m.channel} · CC {m.controller}
                      </span>
                      <span className="text-ink truncate flex-1">{m.target}</span>
                      <Button
                        size="sm"
                        variant="ghost"
                        disabled={disabled}
                        aria-label={`Remove mapping ${m.id}`}
                        onClick={() => void store.removeMidiMapping(m.id)}
                      >
                        <Trash2 className="w-3 h-3" />
                      </Button>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}

        {/* PLUG-INS TAB */}
        {setupTab === "plugins" && (
          <div className="max-w-[820px] flex flex-col gap-3">
            <div className="rounded-[10px] border border-hairline bg-surface p-4 flex flex-col gap-3">
              <div className="flex items-center justify-between gap-2">
                <div>
                  <h2 className="text-[13px] font-semibold text-ink">
                    Scanned VST3 Plug-ins ({plugins.catalog.length})
                  </h2>
                  <p className="text-[11px] text-ink-dim">
                    {plugins.lastScanAtMs
                      ? `Last scanned ${new Date(plugins.lastScanAtMs).toLocaleTimeString()}`
                      : "Scan standard VST3 paths to refresh the catalog."}
                    {plugins.staleEntries > 0 &&
                      ` · ${plugins.staleEntries} entries predate sidechain detection`}
                  </p>
                </div>
                <Button
                  size="sm"
                  variant="primary"
                  disabled={disabled || scanning}
                  onClick={() => void store.rescanPlugins()}
                >
                  <RefreshCw className={cn("w-3 h-3", scanning && "animate-spin")} />
                  <span>{scanning ? "Scanning…" : "Rescan bundles"}</span>
                </Button>
              </div>

              {plugins.windowsAvailable && (
                <div className="pt-2 border-t border-hairline flex items-center gap-2">
                  <input
                    aria-label="Windows installer or program path"
                    type="text"
                    value={winPath}
                    onChange={(e) => setWinPath(e.target.value)}
                    placeholder="Path to Windows installer (.exe / .msi) in Wine prefix…"
                    className="flex-1 h-7 rounded-[5px] border border-hairline bg-base px-2.5 font-mono text-[11px] text-ink placeholder:text-ink-dim"
                  />
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={disabled || !winPath.trim()}
                    onClick={() => {
                      void store.runWindowsProgram(winPath.trim());
                    }}
                  >
                    Run Windows program
                  </Button>
                </div>
              )}

              <div className="flex flex-col gap-1 max-h-[340px] overflow-y-auto">
                {plugins.catalog.length === 0 ? (
                  <span className="text-[12px] text-ink-dim py-2">No plug-ins cataloged.</span>
                ) : (
                  plugins.catalog.map((c) => (
                    <div
                      key={c.buildId}
                      className="min-h-8 py-1 px-2.5 rounded-[6px] border border-hairline bg-base grid grid-cols-[1fr_140px_70px_76px] items-center gap-2 text-[12px]"
                    >
                      <span className="font-medium text-ink truncate" title={c.name}>
                        {c.name}
                      </span>
                      <span className="text-ink-dim truncate" title={c.vendor}>
                        {c.vendor}
                      </span>
                      <span className="font-mono text-[10px] text-ink-dim">
                        {c.platform === "windows" ? "Wine" : "Native"}
                      </span>
                      <div className="flex items-center justify-end gap-1.5">
                        {c.sidechainCapable && (
                          <span className="px-1 rounded-[3px] bg-info-tint border border-info/50 font-mono text-[9px] text-info">
                            SC
                          </span>
                        )}
                        <span className="font-mono text-[10px] text-ink-dim">v{c.version}</span>
                      </div>
                    </div>
                  ))
                )}
              </div>
            </div>

            {plugins.quarantined.length > 0 && (
              <div className="rounded-[10px] border border-fault/50 bg-surface p-4 flex flex-col gap-2">
                <h2 className="text-[13px] font-semibold text-fault">
                  Quarantined Plug-ins ({plugins.quarantined.length})
                </h2>
                <div className="flex flex-col gap-1">
                  {plugins.quarantined.map((q) => (
                    <div
                      key={q.fingerprint}
                      className="h-8 px-2.5 rounded-[6px] border border-hairline bg-base flex items-center justify-between gap-2 text-[12px]"
                    >
                      <span className="font-medium text-ink truncate">{q.name}</span>
                      <span className="font-mono text-[11px] text-fault shrink-0">
                        {q.failures} failures
                      </span>
                      <Button
                        size="sm"
                        variant="warn"
                        disabled={disabled}
                        onClick={() => void store.retryQuarantinedPlugin(q.fingerprint)}
                      >
                        <RotateCcw className="w-3 h-3" />
                        <span>Retry</span>
                      </Button>
                    </div>
                  ))}
                </div>
              </div>
            )}

            {plugins.unavailable.length > 0 && (
              <div className="rounded-[10px] border border-hairline bg-surface p-4 flex flex-col gap-2">
                <h2 className="text-[13px] font-semibold text-ink">
                  Unavailable Plug-ins ({plugins.unavailable.length})
                </h2>
                <div className="flex flex-col gap-1">
                  {plugins.unavailable.map((u, idx) => (
                    <div
                      key={`${u.name}-${idx}`}
                      className="h-8 px-2.5 rounded-[6px] border border-hairline bg-base flex items-center justify-between gap-2 text-[12px]"
                    >
                      <span className="text-ink truncate">{u.name}</span>
                      <span className="text-ink-dim truncate">{u.vendor}</span>
                      <span className="font-mono text-[10px] text-warn shrink-0">{u.reason}</span>
                    </div>
                  ))}
                </div>
              </div>
            )}
          </div>
        )}

        {/* DIAGNOSTICS TAB */}
        {setupTab === "diagnostics" && (
          <div className="max-w-[820px] flex flex-col gap-3">
            <div className="rounded-[10px] border border-hairline bg-surface p-4 flex flex-col gap-2">
              <h2 className="text-[13px] font-semibold text-ink">Worker Diagnostics & Latency</h2>
              {racks.length === 0 ? (
                <span className="text-[12px] text-ink-dim">No racks in session.</span>
              ) : (
                <div className="flex flex-col gap-1">
                  {racks.map((r, idx) => (
                    <div
                      key={r.id}
                      className="min-h-8 py-1 px-2.5 rounded-[6px] border border-hairline bg-base flex items-center justify-between gap-2 font-mono text-[11px]"
                    >
                      <span className="text-ink truncate min-w-[120px]">
                        {String(idx + 1).padStart(2, "0")} {r.name}
                      </span>
                      <span className="text-ink-dim shrink-0">
                        {r.pipelined ? "Pipelined (+1 blk)" : "Same-block"}
                      </span>
                      <span className="text-ink-dim shrink-0">
                        {r.latencySamples !== null ? `${r.latencySamples} smp` : "—"}
                      </span>
                      <span className="text-ink-dim shrink-0">
                        {r.deadlineMisses !== null ? `${r.deadlineMisses} miss` : "—"}
                        {r.restarts > 0 ? ` · ${r.restarts} rst` : ""}
                      </span>
                      <div className="flex items-center gap-1.5 shrink-0">
                        <StateDot state={r.state} />
                        {r.restartFailed && !disabled && (
                          <Button
                            size="sm"
                            variant="warn"
                            onClick={() => void store.retryRackRestart(r.id)}
                          >
                            Retry
                          </Button>
                        )}
                        {r.state === "not-loaded" && r.slots.length > 0 && !disabled && (
                          <Button
                            size="sm"
                            variant="outline"
                            onClick={() => void store.loadRack(r.id)}
                          >
                            Load
                          </Button>
                        )}
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>

            <div className="rounded-[10px] border border-hairline bg-surface p-4 flex flex-col gap-2">
              <h2 className="text-[13px] font-semibold text-ink">
                Host Diagnostics ({diagnostics.length})
              </h2>
              {diagnostics.length === 0 ? (
                <span className="text-[12px] text-ink-dim">No diagnostics recorded.</span>
              ) : (
                <div className="max-h-[240px] overflow-y-auto rounded-[6px] border border-hairline bg-base p-2.5 flex flex-col gap-1 font-mono text-[11px] text-ink-dim">
                  {diagnostics.map((line, i) => (
                    <div key={i} className="break-words">
                      {line}
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
