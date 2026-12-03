import * as React from "react";
import { ExternalLink, Pin, Plus, X } from "lucide-react";
import { PluginThumb, RackFader, RackMeter } from "@/components/RackWidgets";
import { Button, StateDot, Toggle } from "@/components/ui/primitives";
import { spStore, useSpState } from "@/engine/store";
import { SP_LAYOUT } from "@/lib/tokens";
import { cn } from "@/lib/utils";

/**
 * 5-Zone Superposition Rack View (contract superposition/docs/ui-design.md §5):
 * Input (92 px) | Chain (260 px) | Editor Stage (flex-1) | Output (116 px) | Hot Plug-ins (176 px)
 * Zero vertical scroll at 1920×1080 and 1512×982!
 */
export function RackView() {
  const racks = useSpState((s) => s.racks);
  const selectedRackId = useSpState((s) => s.selectedRackId);
  const selectedSlotIndex = useSpState((s) => s.selectedSlotIndex);
  const hotPlugins = useSpState((s) => s.hotPlugins);

  const rack = racks.find((r) => r.id === selectedRackId) ?? racks[0];
  const activeSlot = rack?.slots[selectedSlotIndex] ?? null;
  const loadedCount = rack ? rack.slots.filter(Boolean).length : 0;

  const isPinned = rack
    ? hotPlugins.some((p) => p.rackId === rack.id && p.slotIndex === selectedSlotIndex)
    : false;

  const editorCanvasRef = React.useRef<HTMLCanvasElement>(null);

  React.useEffect(() => {
    const canvas = editorCanvasRef.current;
    if (!canvas || !activeSlot) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const w = 820;
    const h = 440;
    const scale = Math.max(1, Math.floor(window.devicePixelRatio || 1));
    canvas.width = w * scale;
    canvas.height = h * scale;
    ctx.setTransform(scale, 0, 0, scale, 0, 0);

    // Render crisp shrink-to-fit captured/streamed plug-in UI face
    ctx.fillStyle = "#0e1015";
    ctx.fillRect(0, 0, w, h);
    ctx.strokeStyle = "#232323";
    ctx.strokeRect(0.5, 0.5, w - 1, h - 1);

    // Header strip inside plug-in UI
    ctx.fillStyle = "#161920";
    ctx.fillRect(1, 1, w - 2, 36);
    ctx.fillStyle = "#F5F5F5";
    ctx.font = '600 14px "Inter", sans-serif';
    ctx.fillText(activeSlot.name, 16, 23);
    ctx.fillStyle = "#818181";
    ctx.font = '11px "IBM Plex Mono", monospace';
    ctx.fillText(
      `${activeSlot.vendor} · ${activeSlot.platform === "windows" ? "Wine VST3" : "Native VST3"} · ${activeSlot.latencySamples} smp`,
      w - 300,
      23
    );

    // Subtle spectral/EQ grid
    ctx.strokeStyle = "#1f2229";
    for (let x = 60; x < w; x += 80) {
      ctx.beginPath();
      ctx.moveTo(x + 0.5, 48);
      ctx.lineTo(x + 0.5, h - 40);
      ctx.stroke();
    }
    for (let y = 90; y < h - 40; y += 60) {
      ctx.beginPath();
      ctx.moveTo(24, y + 0.5);
      ctx.lineTo(w - 24, y + 0.5);
      ctx.stroke();
    }

    // Plug-in response curve
    ctx.beginPath();
    ctx.moveTo(24, h * 0.58);
    ctx.bezierCurveTo(210, h * 0.65, 340, h * 0.34, 520, h * 0.45);
    ctx.bezierCurveTo(640, h * 0.52, 720, h * 0.38, w - 24, h * 0.46);
    ctx.strokeStyle = activeSlot.accentHue;
    ctx.lineWidth = 2.2;
    ctx.stroke();

    // Accent control dots
    for (const [cx, cy] of [
      [180, h * 0.59],
      [390, h * 0.41],
      [620, h * 0.46],
    ]) {
      ctx.beginPath();
      ctx.arc(cx, cy, 7, 0, Math.PI * 2);
      ctx.fillStyle = activeSlot.accentHue;
      ctx.fill();
    }
  }, [activeSlot]);

  if (!rack) return null;

  return (
    <div data-testid="sp-rack-view" className="flex-1 min-h-0 px-3 pt-2 flex items-stretch gap-2 overflow-hidden">
      {/* 1. Input Strip (92 px) */}
      <aside
        style={{ width: SP_LAYOUT.RACK_INPUT_STRIP }}
        className="shrink-0 rounded-[10px] border border-hairline bg-surface p-2 flex flex-col items-center gap-2 overflow-hidden"
      >
        <span className="text-[11px] font-semibold text-ink-dim">Input</span>
        <button
          type="button"
          onClick={() => spStore.setOverlay({ kind: "route", rackId: rack.id })}
          className="w-full h-6 px-1.5 rounded-[5px] border border-hairline bg-base font-mono text-[11px] text-ink hover:bg-hover-fill cursor-pointer truncate"
        >
          {rack.inputLabel}
        </button>
        <div className="flex-1 min-h-0 flex items-stretch justify-center py-1">
          <RackMeter
            rackId={rack.id}
            mode="in-only"
            mono={!rack.inputLabel.includes("–") && !rack.inputLabel.includes("-")}
          />
        </div>
        <Toggle
          tone="info"
          pressed={rack.bypassed}
          onPressedChange={() => spStore.toggleRackBypass(rack.id)}
          className="w-full"
        >
          Bypass
        </Toggle>
      </aside>

      {/* 2. Chain (260 px) */}
      <section
        style={{ width: SP_LAYOUT.RACK_CHAIN }}
        className="shrink-0 rounded-[10px] border border-hairline bg-surface p-2 flex flex-col gap-1.5 overflow-hidden"
      >
        <div className="flex items-center justify-between px-1 shrink-0">
          <span className="text-[13px] font-semibold text-ink">Chain</span>
          <span className="font-mono text-[11px] text-ink-dim">{loadedCount} of 8</span>
        </div>

        <div className="flex-1 min-h-0 flex flex-col gap-1">
          {rack.slots.map((sl, i) => {
            const isSel = i === selectedSlotIndex;
            if (!sl) {
              return (
                <button
                  key={i}
                  type="button"
                  onClick={() =>
                    spStore.setOverlay({ kind: "plugin-picker", rackId: rack.id, slotIndex: i })
                  }
                  className="flex-1 min-h-0 rounded-[6px] border border-dashed border-hairline hover:border-ink-faint hover:bg-hover-fill px-2 flex items-center gap-1.5 text-[11px] text-ink-dim hover:text-ink cursor-pointer"
                >
                  <Plus className="w-3.5 h-3.5" />
                  <span>Slot {i + 1} · Add plug-in</span>
                </button>
              );
            }
            return (
              <button
                key={sl.id}
                type="button"
                onClick={() => spStore.openSlot(rack.id, i)}
                className={cn(
                  "flex-1 min-h-0 rounded-[6px] border p-1.5 flex items-center gap-2 text-left cursor-pointer",
                  isSel
                    ? "border-2 border-accent bg-info-tint/25"
                    : "border-hairline bg-base hover:bg-hover-fill"
                )}
              >
                <PluginThumb accent={sl.accentHue} name={sl.name} className="w-[64px] h-[34px]" />
                <div className="flex-1 min-w-0 flex flex-col gap-0.5">
                  <div className="flex items-center justify-between gap-1">
                    <span className="text-[12px] font-semibold text-ink truncate">{sl.name}</span>
                    {sl.sidechain && (
                      <span className="px-1 rounded-[3px] bg-info-tint border border-info/50 font-mono text-[9px] text-info shrink-0">
                        SC
                      </span>
                    )}
                  </div>
                  <StateDot
                    state={sl.state}
                    label={
                      sl.state === "ready" || sl.state === "bypassed" || sl.state === "editor-open"
                        ? sl.editorOpen
                          ? "Editor open"
                          : `${sl.bypassed ? "Bypassed" : "Ready"} · ${sl.previewAge}`
                        : undefined
                    }
                  />
                </div>
              </button>
            );
          })}
        </div>
      </section>

      {/* 3. Center Editor Stage (flex-1, shrink-to-fit never > 1:1) */}
      <section className="flex-1 min-w-0 rounded-[10px] border border-hairline bg-surface flex flex-col overflow-hidden">
        {activeSlot ? (
          <>
            <div className="h-[44px] shrink-0 border-b border-hairline px-3 flex items-center justify-between gap-2">
              <div className="flex items-center gap-2 min-w-0">
                <span className="text-[13px] font-semibold text-ink truncate">{activeSlot.name}</span>
                <span className="font-mono text-[11px] text-ink-dim truncate">
                  Slot {selectedSlotIndex + 1} · {activeSlot.vendor}
                </span>
              </div>
              <div className="flex items-center gap-1.5 shrink-0">
                <Button
                  size="sm"
                  variant={activeSlot.sidechain ? "info" : "outline"}
                  onClick={() =>
                    spStore.setOverlay({ kind: "sidechain", rackId: rack.id, slotIndex: selectedSlotIndex })
                  }
                >
                  {activeSlot.sidechain ? `SC · ${activeSlot.sidechain}` : "Sidechain"}
                </Button>
                <Toggle
                  tone="info"
                  pressed={activeSlot.bypassed}
                  onPressedChange={() => spStore.toggleSlotBypass(rack.id, selectedSlotIndex)}
                >
                  Bypass
                </Toggle>
                <Button
                  size="sm"
                  variant={isPinned ? "primary" : "outline"}
                  onClick={() => spStore.togglePinSlot(rack.id, selectedSlotIndex)}
                >
                  <Pin className="w-3 h-3" />
                  <span>{isPinned ? "Pinned" : "Pin"}</span>
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => spStore.toggleSlotPopOut(rack.id, selectedSlotIndex)}
                >
                  <ExternalLink className="w-3 h-3" />
                  <span>{activeSlot.editorPoppedOut ? "Dock" : "Pop out"}</span>
                </Button>
              </div>
            </div>

            <div className="relative flex-1 min-h-0 bg-base p-3 flex items-center justify-center overflow-hidden">
              <canvas
                ref={editorCanvasRef}
                className="pixelated-canvas max-w-full max-h-full w-auto h-auto rounded-[6px] border border-hairline"
              />
              {(!activeSlot.editorOpen || activeSlot.editorPoppedOut) && (
                <div className="absolute inset-0 flex items-center justify-center bg-black/50">
                  <div className="rounded-[10px] border border-hairline bg-surface px-4 py-3 flex flex-col items-center gap-2.5 shadow-2xl">
                    <span className="text-[12px] text-ink-dim">
                      {activeSlot.editorPoppedOut
                        ? "The editor is open in its own window."
                        : "The editor is closed."}
                    </span>
                    <Button
                      size="md"
                      variant="primary"
                      onClick={() =>
                        activeSlot.editorPoppedOut
                          ? spStore.toggleSlotPopOut(rack.id, selectedSlotIndex)
                          : spStore.toggleSlotEditor(rack.id, selectedSlotIndex)
                      }
                    >
                      {activeSlot.editorPoppedOut ? "Dock here" : "Open editor ↩"}
                    </Button>
                  </div>
                </div>
              )}
            </div>
          </>
        ) : (
          <div className="flex-1 flex flex-col items-center justify-center gap-3 text-ink-dim">
            <span className="text-[13px]">Select a plug-in slot or add one to this rack.</span>
            <Button
              size="md"
              variant="primary"
              onClick={() =>
                spStore.setOverlay({ kind: "plugin-picker", rackId: rack.id, slotIndex: selectedSlotIndex })
              }
            >
              Add plug-in
            </Button>
          </div>
        )}
      </section>

      {/* 4. Output Strip (116 px) */}
      <aside
        style={{ width: SP_LAYOUT.RACK_OUTPUT_STRIP }}
        className="shrink-0 rounded-[10px] border border-hairline bg-surface p-2 flex flex-col items-center gap-2 overflow-hidden"
      >
        <span className="text-[11px] font-semibold text-ink-dim">Output</span>
        <button
          type="button"
          onClick={() => spStore.setOverlay({ kind: "route", rackId: rack.id })}
          className="w-full h-6 px-1.5 rounded-[5px] border border-hairline bg-base font-mono text-[11px] text-ink hover:bg-hover-fill cursor-pointer truncate"
        >
          {rack.outputLabel}
        </button>
        <div className="flex-1 min-h-0 w-full flex items-stretch justify-center gap-1.5 py-1">
          <RackMeter rackId={rack.id} mode="lr-only" className="pb-4" />
          <RackFader
            rackId={rack.id}
            rackName={rack.name}
            gainDb={rack.gainDb}
            muted={rack.muted}
            showScale
            onDragLive={(db) => spStore.setRackGainLive(rack.id, db)}
            onCommit={(db) => spStore.setRackGain(rack.id, db)}
          />
        </div>
        <Toggle
          tone="warn"
          pressed={rack.muted}
          onPressedChange={() => spStore.toggleRackMute(rack.id)}
          className="w-full"
        >
          Mute
        </Toggle>
      </aside>

      {/* 5. Hot Plug-ins Rail (176 px) — 2-column compact tile grid fits ALL 12 pins at 1512×982 with zero scroll! */}
      <aside
        style={{ width: SP_LAYOUT.RACK_HOT_RAIL }}
        className="shrink-0 rounded-[10px] border border-hairline bg-surface p-2 flex flex-col justify-between gap-1.5 overflow-hidden"
      >
        <div className="flex items-center justify-between px-0.5 shrink-0">
          <span className="text-[12px] font-semibold text-ink">Hot plug-ins</span>
          <span className="font-mono text-[10px] text-ink-dim">{hotPlugins.length}/12</span>
        </div>

        <div className="flex-1 min-h-0 grid grid-cols-2 grid-rows-6 gap-1 overflow-hidden">
          {hotPlugins.slice(0, 12).map((pin) => {
            const pRack = racks.find((r) => r.id === pin.rackId);
            const pSlot = pRack?.slots[pin.slotIndex];
            if (!pRack || !pSlot) return null;
            const active = pRack.id === rack.id && pin.slotIndex === selectedSlotIndex;
            return (
              <div
                key={`${pin.rackId}-${pin.slotIndex}`}
                onClick={() => spStore.openSlot(pin.rackId, pin.slotIndex)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    e.stopPropagation();
                    spStore.openSlot(pin.rackId, pin.slotIndex);
                  }
                }}
                role="button"
                tabIndex={0}
                className={cn(
                  "group relative rounded-[6px] border p-1 flex flex-col justify-between cursor-pointer overflow-hidden min-h-0",
                  active
                    ? "border-accent bg-info-tint/30"
                    : "border-hairline bg-base hover:bg-hover-fill"
                )}
              >
                <PluginThumb accent={pSlot.accentHue} name={pSlot.name} className="w-full flex-1 min-h-[16px]" />
                <div className="pt-0.5 leading-tight">
                  <div className="text-[10px] font-semibold text-ink truncate">{pSlot.name}</div>
                  <div className="text-[9px] text-ink-dim group-hover:text-ink truncate">
                    {String(pRack.index).padStart(2, "0")} {pRack.name}
                  </div>
                </div>
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    spStore.togglePinSlot(pin.rackId, pin.slotIndex);
                  }}
                  aria-label={`Unpin ${pSlot.name}`}
                  className="hidden group-hover:flex absolute top-0.5 right-0.5 w-4 h-4 rounded-full bg-surface border border-hairline items-center justify-center text-ink cursor-pointer"
                >
                  <X className="w-2.5 h-2.5" />
                </button>
              </div>
            );
          })}
        </div>

        <Button
          size="sm"
          variant="outline"
          disabled={!activeSlot}
          onClick={() => spStore.togglePinSlot(rack.id, selectedSlotIndex)}
          className="w-full shrink-0"
        >
          {isPinned ? "Unpin selected" : "+ Pin selected"}
        </Button>
      </aside>
    </div>
  );
}
