import { ChevronLeft, ChevronRight, Minus, Plus, Save } from "lucide-react";
import { CallbackLoadBars } from "@/components/RackWidgets";
import { Button, SegmentedControl, SegmentedControlItem } from "@/components/ui/primitives";
import { spStore, useSpState } from "@/engine/store";
import type { SpScreen } from "@/engine/types";
import { cn } from "@/lib/utils";

/**
 * 52 px Single-Row Top Bar (contract superposition/docs/ui-design.md §3).
 * Deterministic truncation priority at 1512 px: status message -> session name -> device name.
 */
export function TopBar() {
  const sessionName = useSpState((s) => s.sessionName);
  const dirty = useSpState((s) => s.dirty);
  const screen = useSpState((s) => s.screen);
  const racks = useSpState((s) => s.racks);
  const selectedRackId = useSpState((s) => s.selectedRackId);
  const engineOnline = useSpState((s) => s.engineOnline);
  const deviceName = useSpState((s) => s.deviceName);
  const sampleRateHz = useSpState((s) => s.sampleRateHz);
  const bufferFrames = useSpState((s) => s.bufferFrames);
  const latencyMs = useSpState((s) => s.latencyMs);
  const cpuLoadPct = useSpState((s) => s.cpuLoadPct);
  const misses = useSpState((s) => s.misses);
  const restarts = useSpState((s) => s.restarts);
  const statusMessage = useSpState((s) => s.statusMessage);

  const selectedRack = racks.find((r) => r.id === selectedRackId) ?? racks[0];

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
        <span className="text-hairline shrink-0">/</span>
        <span className="text-[12px] text-ink truncate max-w-[160px]">{sessionName}</span>
        {dirty && <span className="text-[11px] text-ink-dim shrink-0">· unsaved</span>}
      </div>

      {/* Rack selector ‹ 01 Vox › */}
      <div className="flex items-center gap-0.5 rounded-[6px] border border-hairline bg-base p-0.5 shrink-0">
        <button
          type="button"
          onClick={() => spStore.stepRack(-1)}
          aria-label="Previous rack"
          className="h-6 w-6 rounded-[4px] flex items-center justify-center text-ink-dim hover:bg-hover-fill hover:text-ink cursor-pointer"
        >
          <ChevronLeft className="w-3.5 h-3.5" />
        </button>
        <button
          type="button"
          onClick={() => spStore.setScreen("rack")}
          className="h-6 px-2 rounded-[4px] text-[12px] font-semibold text-ink hover:bg-hover-fill cursor-pointer flex items-center gap-1.5"
        >
          <span className="font-mono text-[11px] text-ink-dim tabular-nums">
            {selectedRack ? String(selectedRack.index).padStart(2, "0") : "--"}
          </span>
          <span className="max-w-[96px] truncate">{selectedRack?.name ?? "None"}</span>
        </button>
        <button
          type="button"
          onClick={() => spStore.stepRack(1)}
          aria-label="Next rack"
          className="h-6 w-6 rounded-[4px] flex items-center justify-center text-ink-dim hover:bg-hover-fill hover:text-ink cursor-pointer"
        >
          <ChevronRight className="w-3.5 h-3.5" />
        </button>
      </div>

      {/* Mode tabs */}
      <SegmentedControl
        aria-label="View mode"
        value={screen}
        onValueChange={(v) => spStore.setScreen(v as SpScreen)}
        className="shrink-0"
      >
        <SegmentedControlItem value="overview">Overview</SegmentedControlItem>
        <SegmentedControlItem value="rack">Rack</SegmentedControlItem>
        <SegmentedControlItem value="setup">Setup</SegmentedControlItem>
      </SegmentedControl>

      {/* Latest status message (first to truncate on narrower 1512 px displays) */}
      <span className="flex-1 min-w-0 text-[12px] text-ink-dim truncate text-right">
        {statusMessage}
      </span>

      {/* Engine pill + mono readouts */}
      <div className="flex items-center gap-2 shrink-0">
        <div className="h-[30px] px-2.5 rounded-full border border-hairline bg-base flex items-center gap-1.5">
          <span
            className={cn("w-2 h-2 rounded-full", engineOnline ? "bg-success" : "bg-ink-faint")}
          />
          <span className="text-[12px] font-medium text-ink">
            {engineOnline ? "Demo" : "Offline"}
          </span>
          <span className="text-[12px] text-ink-dim max-w-[130px] truncate">· {deviceName}</span>
        </div>

        <span className="font-mono text-[12px] text-ink-dim tabular-nums">
          {sampleRateHz / 1000}k · {bufferFrames} · {latencyMs.toFixed(1)}ms · {cpuLoadPct}% · {misses} miss
          {restarts > 0 && <span className="text-warn ml-1">· {restarts} rst</span>}
        </span>

        <Button
          size="md"
          variant="outline"
          onClick={() => spStore.toggleEngine()}
        >
          {engineOnline ? "Stop" : "Start"}
        </Button>

        <Button
          size="md"
          variant="primary"
          onClick={() => spStore.saveSession()}
        >
          <Save className="w-3.5 h-3.5" />
          <span>Save</span>
          <span className="font-mono text-[10px] opacity-80">⌘S</span>
        </Button>
      </div>
    </header>
  );
}

/** Optional Fault Banner under the Top Bar (contract §7). */
export function FaultBanner() {
  const faultBanner = useSpState((s) => s.faultBanner);
  if (!faultBanner) return null;
  return (
    <div className="mx-3 mt-2 px-3 py-1.5 rounded-[10px] border border-fault bg-fault-tint flex items-center justify-between gap-3 shrink-0">
      <div className="flex items-center gap-2 min-w-0">
        <span className="w-2 h-2 rounded-full bg-fault shrink-0" />
        <span className="text-[12px] font-semibold text-fault">Fault</span>
        <span className="text-[12px] text-ink truncate">{faultBanner}</span>
      </div>
      <Button size="sm" variant="fault" onClick={() => spStore.dismissFault()}>
        Dismiss <span className="font-mono text-[10px]">Esc</span>
      </Button>
    </div>
  );
}

/** Floating Scene & Callback Bar at the bottom (contract §7). */
export function SceneBar() {
  const scenes = useSpState((s) => s.scenes);
  const activeSceneId = useSpState((s) => s.activeSceneId);
  const engineOnline = useSpState((s) => s.engineOnline);
  const fadeMs = useSpState((s) => s.fadeMs);

  return (
    <div className="px-3 pb-2.5 pt-1.5 shrink-0">
      <footer
        data-testid="sp-scene-bar"
        className="h-[44px] rounded-[14px] border border-hairline bg-surface px-3 flex items-center gap-3 overflow-hidden"
      >
        <span className="text-[11px] font-semibold text-ink-dim shrink-0">Scene</span>

        {/* Scrollable scene pills container ONLY (zero page scroll) */}
        <div className="flex-1 min-w-0 flex items-center gap-1.5 overflow-x-auto">
          {scenes.map((sc) => {
            const active = sc.id === activeSceneId;
            return (
              <button
                key={sc.id}
                type="button"
                onClick={() => spStore.recallScene(sc.id)}
                className={cn(
                  "h-7 px-2.5 rounded-full border text-[12px] whitespace-nowrap cursor-pointer flex items-center gap-1.5 shrink-0",
                  active
                    ? engineOnline
                      ? "bg-accent border-accent text-accent-ink font-semibold"
                      : "bg-segment-off border-ink-faint text-ink-dim"
                    : "bg-base border-hairline text-ink hover:bg-hover-fill"
                )}
              >
                <span className="font-mono text-[10px] opacity-75">{sc.index}</span>
                <span>{sc.name}</span>
              </button>
            );
          })}
        </div>

        {/* Fade stepper */}
        <div className="flex items-center gap-1 shrink-0 pl-2 border-l border-hairline">
          <span className="text-[11px] text-ink-dim mr-0.5">Fade</span>
          <Button
            size="sm"
            variant="outline"
            onClick={() => spStore.stepFadeMs(-50)}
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
            onClick={() => spStore.stepFadeMs(50)}
            aria-label="Increase fade"
            className="w-6 px-0"
          >
            <Plus className="w-3 h-3" />
          </Button>
        </div>

        <div className="flex items-center gap-1 shrink-0">
          <Button size="sm" variant="outline" onClick={() => spStore.updateActiveScene()}>
            Update
          </Button>
          <Button
            size="sm"
            variant="outline"
            onClick={() => spStore.setOverlay({ kind: "scene-editor" })}
          >
            Edit
          </Button>
        </div>

        {/* 12-bar Callback Load + Capture */}
        <div className="flex items-center gap-2 shrink-0 pl-2 border-l border-hairline">
          <span className="text-[11px] text-ink-dim">Callback</span>
          <CallbackLoadBars />
          <Button size="md" variant="primary" onClick={() => spStore.captureScene()}>
            <span>Capture</span>
            <span className="font-mono text-[10px] opacity-80">⌘⇧C</span>
          </Button>
        </div>
      </footer>
    </div>
  );
}
