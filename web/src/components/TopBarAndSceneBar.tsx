import { ChevronLeft, ChevronRight, Minus, Plus, Save } from "lucide-react";
import { CallbackLoadBars, EngineTelemetryReadout } from "@/components/RackWidgets";
import { Button, SegmentedControl, SegmentedControlItem } from "@/components/ui/primitives";
import { useSpState, useSpStore } from "@/engine/store";
import type { SpScreen } from "@/engine/types";
import { cn } from "@/lib/utils";

/**
 * 52 px Single-Row Top Bar (contract superposition/docs/ui-design.md §3).
 * Deterministic truncation priority at 1512 px: status message -> session name -> device name.
 */
export function TopBar() {
  const store = useSpStore();
  const mode = useSpState((s) => s.mode);
  const syncState = useSpState((s) => s.syncState);
  const snapshot = useSpState((s) => s.snapshot);
  const screen = useSpState((s) => s.screen);
  const selectedRackId = useSpState((s) => s.selectedRackId);
  const saving = useSpState((s) => s.saving);
  const engineBusy = useSpState((s) => s.engineBusy);
  const localStatus = useSpState((s) => s.localStatus);

  const racks = snapshot?.racks ?? [];
  const selectedIndex = racks.findIndex((r) => r.id === selectedRackId);
  const selectedRack = selectedIndex >= 0 ? racks[selectedIndex] : racks[0];
  const selectedRackNum = selectedRack ? (selectedIndex >= 0 ? selectedIndex + 1 : 1) : null;

  const sessionName = snapshot?.session.name ?? (syncState === "hydrating" ? "Loading…" : "Offline");
  const dirty = snapshot?.session.dirty ?? false;
  const engine = snapshot?.engine;
  const engineState = engine?.state ?? "offline";
  const engineOnline = engineState === "online";
  const statusMessage = localStatus ?? snapshot?.status ?? "";

  const isDemo = mode === "demo";
  const isReady = syncState === "ready" && snapshot !== null;

  const engineDotClass = isDemo
    ? "bg-warn"
    : syncState === "error"
      ? "bg-fault"
      : engineState === "online"
        ? "bg-success"
        : engineState === "reconnecting"
          ? "bg-warn"
          : "bg-ink-faint";

  const engineLabel = isDemo
    ? "Demo"
    : syncState === "hydrating"
      ? "Connecting"
      : syncState === "error"
        ? "Disconnected"
        : engineState === "online"
          ? "Online"
          : engineState === "reconnecting"
            ? "Reconnecting"
            : "Offline";

  const deviceLabel = isDemo
    ? "No host"
    : engine?.outputDevice ?? (syncState === "ready" ? "No output" : "—");

  return (
    <header
      data-testid="sp-topbar"
      className="h-[52px] shrink-0 border-b border-hairline bg-surface px-3 flex items-center gap-2.5 overflow-hidden whitespace-nowrap"
    >
      {/* Wordmark + Session Name */}
      <div className="flex items-center gap-2 min-w-0 shrink">
        <span className="text-[14px] font-semibold tracking-tight text-ink shrink-0">
          Superposition
        </span>
        {isDemo && (
          <span
            data-testid="sp-demo-badge"
            className="px-1.5 py-0.5 rounded-[4px] border border-warn bg-warn-tint font-mono text-[10px] font-semibold text-warn shrink-0"
          >
            DEMO
          </span>
        )}
        <span className="text-hairline shrink-0">/</span>
        <span className="text-[12px] text-ink truncate max-w-[160px]">{sessionName}</span>
        {dirty && <span className="text-[11px] text-ink-dim shrink-0">· unsaved</span>}
      </div>

      {/* Rack selector ‹ 01 Vox › */}
      <div className="flex items-center gap-0.5 rounded-[6px] border border-hairline bg-base p-0.5 shrink-0">
        <button
          type="button"
          onClick={() => store.stepRack(-1)}
          disabled={racks.length === 0}
          aria-label="Previous rack"
          className="h-6 w-6 rounded-[4px] flex items-center justify-center text-ink-dim hover:bg-hover-fill hover:text-ink disabled:opacity-40 cursor-pointer"
        >
          <ChevronLeft className="w-3.5 h-3.5" />
        </button>
        <button
          type="button"
          onClick={() => store.setScreen("rack")}
          disabled={racks.length === 0}
          className="h-6 px-2 rounded-[4px] text-[12px] font-semibold text-ink hover:bg-hover-fill disabled:opacity-40 cursor-pointer flex items-center gap-1.5"
        >
          <span className="font-mono text-[11px] text-ink-dim tabular-nums">
            {selectedRackNum !== null ? String(selectedRackNum).padStart(2, "0") : "--"}
          </span>
          <span className="max-w-[96px] truncate">{selectedRack?.name ?? "None"}</span>
        </button>
        <button
          type="button"
          onClick={() => store.stepRack(1)}
          disabled={racks.length === 0}
          aria-label="Next rack"
          className="h-6 w-6 rounded-[4px] flex items-center justify-center text-ink-dim hover:bg-hover-fill hover:text-ink disabled:opacity-40 cursor-pointer"
        >
          <ChevronRight className="w-3.5 h-3.5" />
        </button>
      </div>

      {/* Mode tabs */}
      <SegmentedControl
        aria-label="View mode"
        value={screen}
        onValueChange={(v) => store.setScreen(v as SpScreen)}
        className="shrink-0"
      >
        <SegmentedControlItem value="overview">Overview</SegmentedControlItem>
        <SegmentedControlItem value="rack">Rack</SegmentedControlItem>
        <SegmentedControlItem value="setup">Setup</SegmentedControlItem>
      </SegmentedControl>

      {/* Latest status message (first to truncate on narrower 1512 px displays) */}
      <span
        data-testid="sp-status-message"
        className="flex-1 min-w-0 text-[12px] text-ink-dim truncate text-right"
        title={statusMessage}
      >
        {statusMessage}
      </span>

      {/* Engine pill + mono readouts */}
      <div className="flex items-center gap-2 shrink-0">
        <div
          data-testid="sp-engine-pill"
          className="h-[30px] px-2.5 rounded-full border border-hairline bg-base flex items-center gap-1.5"
        >
          <span className={cn("w-2 h-2 rounded-full", engineDotClass)} />
          <span className="text-[12px] font-medium text-ink">{engineLabel}</span>
          <span className="text-[12px] text-ink-dim max-w-[130px] truncate">· {deviceLabel}</span>
        </div>

        <span className="font-mono text-[12px] text-ink-dim tabular-nums">
          {engine ? (
            <>
              {engine.sampleRateHz / 1000}k · {engine.bufferFrames} ·{" "}
              {engine.bufferLatencyMs.toFixed(1)}ms ·{" "}
              <EngineTelemetryReadout
                fallbackOnline={engineOnline}
                fallbackCpuLoad={engine.cpuLoad}
                fallbackMisses={engine.deadlineMisses}
              />
              {engine.restarts > 0 && (
                <span className="text-warn ml-1">· {engine.restarts} rst</span>
              )}
            </>
          ) : (
            "—"
          )}
        </span>

        <Button
          size="md"
          variant="outline"
          disabled={!isReady || isDemo || engineBusy}
          onClick={() => void store.toggleEngine()}
        >
          {engineBusy ? "…" : engineOnline ? "Stop" : "Start"}
        </Button>

        <Button
          size="md"
          variant="primary"
          disabled={!isReady || saving}
          onClick={() => void store.saveSession()}
        >
          <Save className="w-3.5 h-3.5" />
          <span>{saving ? "Saving…" : "Save"}</span>
          <span className="font-mono text-[10px] opacity-80">⌘S</span>
        </Button>
      </div>
    </header>
  );
}

/** Optional Fault Banner under the Top Bar (contract §7). */
export function FaultBanner() {
  const store = useSpStore();
  const hostFault = useSpState((s) => s.snapshot?.fault ?? null);
  const localFault = useSpState((s) => s.localFault);
  const message = localFault ?? hostFault;
  if (!message) return null;
  return (
    <div
      data-testid="sp-fault-banner"
      role="alert"
      className="mx-3 mt-2 px-3 py-1.5 rounded-[10px] border border-fault bg-fault-tint flex items-center justify-between gap-3 shrink-0"
    >
      <div className="flex items-center gap-2 min-w-0">
        <span className="w-2 h-2 rounded-full bg-fault shrink-0" />
        <span className="text-[12px] font-semibold text-fault shrink-0">Fault</span>
        <span className="text-[12px] text-ink truncate" title={message}>
          {message}
        </span>
      </div>
      <Button size="sm" variant="fault" onClick={() => void store.dismissFault()}>
        Dismiss <span className="font-mono text-[10px]">Esc</span>
      </Button>
    </div>
  );
}

/** Pending crash-recovery banner when the host recovered an autosave after an unclean exit. */
export function RecoveryBanner() {
  const store = useSpStore();
  const recovery = useSpState((s) => s.snapshot?.session.recovery ?? null);
  const online = useSpState((s) => s.snapshot?.engine.state === "online");
  if (!recovery) return null;

  const recoveredAt = new Date(recovery.recoveredAtMs).toLocaleTimeString();
  return (
    <div
      data-testid="sp-recovery-banner"
      className="mx-3 mt-2 px-3 py-1.5 rounded-[10px] border border-warn bg-warn-tint flex items-center justify-between gap-3 shrink-0"
    >
      <div className="flex items-center gap-2 min-w-0">
        <span className="w-2 h-2 rounded-full bg-warn shrink-0" />
        <span className="text-[12px] font-semibold text-warn shrink-0">Recovered session</span>
        <span className="text-[12px] text-ink truncate">
          Autosaved at {recoveredAt} after an unclean shutdown. Keep it or revert to the last explicit save.
        </span>
      </div>
      <div className="flex items-center gap-1.5 shrink-0">
        <Button size="sm" variant="warn" onClick={() => void store.restoreRecovery()}>
          Keep recovered
        </Button>
        <Button
          size="sm"
          variant="outline"
          disabled={online}
          title={online ? "Stop the engine to discard recovery" : undefined}
          onClick={() => void store.discardRecovery()}
        >
          Discard
        </Button>
      </div>
    </div>
  );
}

/** Floating Scene & Callback Bar at the bottom (contract §7). */
export function SceneBar() {
  const store = useSpStore();
  const syncState = useSpState((s) => s.syncState);
  const mode = useSpState((s) => s.mode);
  const snapshot = useSpState((s) => s.snapshot);

  const scenes = snapshot?.scenes ?? [];
  const activeSceneId = snapshot?.activeSceneId ?? null;
  const engineOnline = snapshot?.engine.state === "online";
  const fadeMs = snapshot?.fadeMs ?? 250;
  const disabled = syncState !== "ready" || mode === "demo";
  const editableSceneId = activeSceneId ?? scenes[0]?.id ?? null;

  return (
    <div className="px-3 pb-2.5 pt-1.5 shrink-0">
      <footer
        data-testid="sp-scene-bar"
        className="h-[44px] rounded-[14px] border border-hairline bg-surface px-3 flex items-center gap-3 overflow-hidden"
      >
        <span className="text-[11px] font-semibold text-ink-dim shrink-0">Scene</span>

        {/* Scrollable scene pills container ONLY (zero page scroll) */}
        <div className="flex-1 min-w-0 flex items-center gap-1.5 overflow-x-auto">
          {scenes.length === 0 ? (
            <span className="text-[11px] text-ink-dim">No scenes captured</span>
          ) : (
            scenes.map((sc, idx) => {
              const active = sc.id === activeSceneId;
              return (
                <button
                  key={sc.id}
                  type="button"
                  disabled={disabled}
                  onClick={() => void store.recallScene(sc.id)}
                  className={cn(
                    "h-7 px-2.5 rounded-full border text-[12px] whitespace-nowrap cursor-pointer disabled:opacity-50 flex items-center gap-1.5 shrink-0",
                    active
                      ? engineOnline
                        ? "bg-accent border-accent text-accent-ink font-semibold"
                        : "bg-segment-off border-ink-faint text-ink"
                      : "bg-base border-hairline text-ink hover:bg-hover-fill"
                  )}
                >
                  <span className="font-mono text-[10px] opacity-75">{idx + 1}</span>
                  <span>{sc.name}</span>
                </button>
              );
            })
          )}
        </div>

        {/* Fade stepper */}
        <div className="flex items-center gap-1 shrink-0 pl-2 border-l border-hairline">
          <span className="text-[11px] text-ink-dim mr-0.5">Fade</span>
          <Button
            size="sm"
            variant="outline"
            disabled={disabled}
            onClick={() => void store.stepFadeMs(-50)}
            aria-label="Decrease fade"
            className="w-6 px-0"
          >
            <Minus className="w-3 h-3" />
          </Button>
          <span className="font-mono text-[11px] text-ink tabular-nums w-[50px] text-center">
            {fadeMs} ms
          </span>
          <Button
            size="sm"
            variant="outline"
            disabled={disabled}
            onClick={() => void store.stepFadeMs(50)}
            aria-label="Increase fade"
            className="w-6 px-0"
          >
            <Plus className="w-3 h-3" />
          </Button>
        </div>

        <div className="flex items-center gap-1 shrink-0">
          <Button
            size="sm"
            variant="outline"
            disabled={disabled || !activeSceneId}
            onClick={() => void store.updateActiveScene()}
          >
            Update
          </Button>
          <Button
            size="sm"
            variant="outline"
            disabled={disabled || !editableSceneId}
            onClick={() => {
              if (editableSceneId) {
                store.setOverlay({ kind: "scene-editor", sceneId: editableSceneId });
              }
            }}
          >
            Edit
          </Button>
        </div>

        {/* 12-bar Callback Load + Capture */}
        <div className="flex items-center gap-2 shrink-0 pl-2 border-l border-hairline">
          <span className="text-[11px] text-ink-dim">Callback</span>
          <CallbackLoadBars />
          <Button
            size="md"
            variant="primary"
            disabled={disabled}
            onClick={() => void store.captureScene()}
          >
            <span>Capture</span>
            <span className="font-mono text-[10px] opacity-80">⌘⇧C</span>
          </Button>
        </div>
      </footer>
    </div>
  );
}
