import * as React from "react";
import {
  ArrowDown,
  ArrowUp,
  Check,
  ExternalLink,
  Pencil,
  Pin,
  Plus,
  RotateCcw,
  Trash2,
  X,
} from "lucide-react";
import { RackFader, RackMeter } from "@/components/RackWidgets";
import { useDockedWindow, WindowGroup } from "@/components/StreamedWindows";
import { Button, StateDot, Toggle, type SlotStateTone } from "@/components/ui/primitives";
import type { SlotView } from "@/engine/hostApi";
import { useSpState, useSpStore } from "@/engine/store";
import { SP_LAYOUT } from "@/lib/tokens";
import { cn } from "@/lib/utils";

function formatPreviewAge(capturedAtMs: number | null): string {
  if (capturedAtMs === null) return "None captured";
  const diffSec = Math.max(0, Math.floor((Date.now() - capturedAtMs) / 1000));
  if (diffSec < 15) return "Just now";
  if (diffSec < 60) return `${diffSec}s ago`;
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin} min ago`;
  const diffHr = Math.floor(diffMin / 60);
  return `${diffHr}h ago`;
}

function slotTone(slot: SlotView): SlotStateTone {
  if (slot.editorOpen && (slot.state === "ready" || slot.state === "bypassed")) {
    return "editor-open";
  }
  return slot.state;
}

/**
 * 5-Zone Superposition Rack View (contract superposition/docs/ui-design.md §5):
 * Input (92 px) | Chain (260 px) | Editor Stage (flex-1) | Output (116 px) | Hot Plug-ins (176 px)
 */
export function RackView() {
  const store = useSpStore();
  const syncState = useSpState((s) => s.syncState);
  const mode = useSpState((s) => s.mode);
  const snapshot = useSpState((s) => s.snapshot);
  const selectedRackId = useSpState((s) => s.selectedRackId);
  const selectedSlotIndex = useSpState((s) => s.selectedSlotIndex);

  const racks = snapshot?.racks ?? [];
  const hotPlugins = snapshot?.hotPlugins ?? [];
  const rack = racks.find((r) => r.id === selectedRackId) ?? racks[0] ?? null;
  const activeSlot = rack?.slots[selectedSlotIndex] ?? null;
  const docked = useDockedWindow();
  const loadedCount = rack ? rack.slots.length : 0;
  const disabled = syncState !== "ready" || mode === "demo";

  const [renaming, setRenaming] = React.useState(false);
  const [nameDraft, setNameDraft] = React.useState("");

  React.useEffect(() => {
    setRenaming(false);
  }, [rack?.id]);

  if (!snapshot) {
    return (
      <div className="flex-1 flex items-center justify-center text-[13px] text-ink-dim">
        {syncState === "error" ? "Host unavailable." : "Loading session from host…"}
      </div>
    );
  }

  if (!rack) {
    return (
      <div
        data-testid="sp-rack-view"
        className="flex-1 flex flex-col items-center justify-center gap-3 text-ink-dim"
      >
        <span className="text-[13px]">No racks in this session yet.</span>
        {!disabled && (
          <Button size="md" variant="primary" onClick={() => void store.addRack()}>
            + Add rack
          </Button>
        )}
      </div>
    );
  }

  const isPinned = activeSlot
    ? hotPlugins.some((p) => p.rackId === rack.id && p.slotId === activeSlot.id)
    : false;

  const sampleRateHz = snapshot.engine.sampleRateHz;
  const latencyMs =
    rack.latencySamples !== null ? ((rack.latencySamples * 1000) / sampleRateHz).toFixed(2) : null;

  const startRename = () => {
    setNameDraft(rack.name);
    setRenaming(true);
  };

  const commitRename = async () => {
    const trimmed = nameDraft.trim();
    if (!trimmed || trimmed === rack.name) {
      setRenaming(false);
      return;
    }
    const res = await store.renameRack(rack.id, trimmed);
    if (res.ok) setRenaming(false);
  };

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
          disabled={disabled}
          onClick={() => store.setOverlay({ kind: "route", rackId: rack.id })}
          className={cn(
            "w-full h-6 px-1.5 rounded-[5px] border font-mono text-[11px] cursor-pointer truncate disabled:opacity-50",
            !rack.routeFits
              ? "bg-warn-tint border-warn text-warn"
              : "bg-base border-hairline text-ink hover:bg-hover-fill"
          )}
        >
          {rack.inputLabel}
        </button>
        <div className="flex-1 min-h-0 flex items-stretch justify-center py-1">
          <RackMeter
            rackId={rack.id}
            mode="in-only"
            mono={rack.route.input?.kind === "mono"}
          />
        </div>
        <Toggle
          tone="info"
          disabled={disabled}
          pressed={rack.bypassed}
          onPressedChange={() => void store.toggleRackBypass(rack.id)}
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
        <div className="flex items-center justify-between gap-1 px-1 shrink-0 min-h-[26px]">
          {renaming ? (
            <div className="flex items-center gap-1 flex-1 min-w-0">
              <input
                aria-label="Rack name"
                type="text"
                value={nameDraft}
                autoFocus
                onChange={(e) => setNameDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void commitRename();
                  if (e.key === "Escape") setRenaming(false);
                }}
                className="flex-1 min-w-0 h-6 rounded-[4px] border border-accent bg-base px-1.5 text-[12px] text-ink"
              />
              <button
                type="button"
                aria-label="Save rack name"
                onClick={() => void commitRename()}
                className="h-6 w-6 rounded-[4px] bg-accent text-accent-ink flex items-center justify-center cursor-pointer shrink-0"
              >
                <Check className="w-3 h-3" />
              </button>
              <button
                type="button"
                aria-label="Cancel rename"
                onClick={() => setRenaming(false)}
                className="h-6 w-6 rounded-[4px] border border-hairline bg-base text-ink-dim hover:text-ink flex items-center justify-center cursor-pointer shrink-0"
              >
                <X className="w-3 h-3" />
              </button>
            </div>
          ) : (
            <>
              <div className="flex items-center gap-1 min-w-0">
                <span className="text-[13px] font-semibold text-ink truncate" title={rack.name}>
                  {rack.name}
                </span>
                {!disabled && (
                  <button
                    type="button"
                    aria-label="Rename rack"
                    onClick={startRename}
                    className="h-5 w-5 rounded-[4px] text-ink-dim hover:bg-hover-fill hover:text-ink flex items-center justify-center cursor-pointer shrink-0"
                  >
                    <Pencil className="w-3 h-3" />
                  </button>
                )}
              </div>
              <div className="flex items-center gap-1.5 shrink-0">
                <span className="font-mono text-[11px] text-ink-dim">{loadedCount}/8</span>
                {!disabled && (
                  <button
                    type="button"
                    aria-label="Remove rack"
                    title="Remove rack"
                    onClick={() => void store.removeRack(rack.id)}
                    className="h-5 w-5 rounded-[4px] text-ink-dim hover:bg-fault-tint hover:text-fault flex items-center justify-center cursor-pointer"
                  >
                    <Trash2 className="w-3 h-3" />
                  </button>
                )}
              </div>
            </>
          )}
        </div>

        <div className="flex-1 min-h-0 flex flex-col gap-1">
          {Array.from({ length: SP_LAYOUT.SLOT_COUNT }, (_, i) => {
            const sl = rack.slots[i];
            const isSel = i === selectedSlotIndex;
            if (!sl) {
              return (
                <button
                  key={`empty-${i}`}
                  type="button"
                  disabled={disabled}
                  onClick={() => {
                    store.selectSlot(rack.id, i);
                    store.setOverlay({ kind: "plugin-picker", rackId: rack.id });
                  }}
                  className="flex-1 min-h-0 rounded-[6px] border border-dashed border-hairline hover:border-ink-faint hover:bg-hover-fill disabled:opacity-40 px-2 flex items-center gap-1.5 text-[11px] text-ink-dim hover:text-ink cursor-pointer"
                >
                  <Plus className="w-3.5 h-3.5" />
                  <span>Slot {i + 1} · Add plug-in</span>
                </button>
              );
            }
            return (
              <div
                key={sl.id}
                role="button"
                tabIndex={0}
                onClick={() => store.selectSlot(rack.id, i)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    store.selectSlot(rack.id, i);
                  }
                }}
                className={cn(
                  "group flex-1 min-h-0 rounded-[6px] border px-2 py-1 flex items-center gap-2 text-left cursor-pointer",
                  isSel
                    ? "border-2 border-accent bg-info-tint/25"
                    : "border-hairline bg-base hover:bg-hover-fill"
                )}
              >
                <span className="font-mono text-[10px] text-ink-dim w-4 text-center shrink-0">
                  {i + 1}
                </span>
                <div className="flex-1 min-w-0 flex flex-col gap-0.5">
                  <div className="flex items-center justify-between gap-1">
                    <span className="text-[12px] font-semibold text-ink truncate">{sl.name}</span>
                    <div className="flex items-center gap-1 shrink-0">
                      {sl.sidechain && (
                        <span className="px-1 rounded-[3px] bg-info-tint border border-info/50 font-mono text-[9px] text-info">
                          SC
                        </span>
                      )}
                      <span className="font-mono text-[9px] text-ink-dim">
                        {sl.platform === "windows" ? "WIN" : sl.platform === "native" ? "NAT" : "—"}
                      </span>
                    </div>
                  </div>
                  <StateDot state={slotTone(sl)} />
                </div>
                {!disabled && loadedCount > 1 && (
                  <div className="hidden group-hover:flex flex-col gap-0.5 shrink-0">
                    <button
                      type="button"
                      disabled={i === 0}
                      aria-label={`Move ${sl.name} up`}
                      onClick={(e) => {
                        e.stopPropagation();
                        void store.swapSlots(rack.id, i, i - 1);
                      }}
                      className="h-3.5 w-4 rounded-[2px] bg-surface border border-hairline flex items-center justify-center text-ink-dim hover:text-ink disabled:opacity-30 cursor-pointer"
                    >
                      <ArrowUp className="w-2.5 h-2.5" />
                    </button>
                    <button
                      type="button"
                      disabled={i === loadedCount - 1}
                      aria-label={`Move ${sl.name} down`}
                      onClick={(e) => {
                        e.stopPropagation();
                        void store.swapSlots(rack.id, i, i + 1);
                      }}
                      className="h-3.5 w-4 rounded-[2px] bg-surface border border-hairline flex items-center justify-center text-ink-dim hover:text-ink disabled:opacity-30 cursor-pointer"
                    >
                      <ArrowDown className="w-2.5 h-2.5" />
                    </button>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      </section>

      {/* 3. Center Plug-in Stage (flex-1) — real state & native window controls, no fake pictures */}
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
                  disabled={disabled}
                  variant={activeSlot.sidechain ? "info" : "outline"}
                  onClick={() =>
                    store.setOverlay({
                      kind: "sidechain",
                      rackId: rack.id,
                      slotId: activeSlot.id,
                    })
                  }
                >
                  {activeSlot.sidechainLabel ?? "Sidechain"}
                </Button>
                <Toggle
                  tone="info"
                  disabled={disabled}
                  pressed={activeSlot.bypassed}
                  onPressedChange={() => void store.toggleSlotBypass(rack.id, activeSlot.id)}
                >
                  Bypass
                </Toggle>
                <Button
                  size="sm"
                  disabled={disabled}
                  variant={isPinned ? "primary" : "outline"}
                  onClick={() => void store.togglePinSlot(rack.id, activeSlot.id)}
                >
                  <Pin className="w-3 h-3" />
                  <span>{isPinned ? "Pinned" : "Pin"}</span>
                </Button>
                <Button
                  size="sm"
                  disabled={disabled}
                  variant="outline"
                  aria-label="Remove plug-in"
                  onClick={() => void store.removeSlot(rack.id, activeSlot.id)}
                >
                  <Trash2 className="w-3 h-3" />
                </Button>
              </div>
            </div>

            {docked ? (
              <div data-testid="sp-editor-stage" className="flex-1 min-h-0 bg-base flex flex-col">
                <div className="h-9 shrink-0 px-3 flex items-center justify-between gap-2 border-b border-hairline">
                  <span className="text-[12px] text-ink truncate">
                    <strong className="font-semibold">{activeSlot.name}</strong>
                    <span className="text-ink-dim"> · {activeSlot.vendor}</span>
                  </span>
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={disabled}
                    onClick={() => void store.closeEditor(rack.id, activeSlot.id)}
                  >
                    Close Editor
                  </Button>
                </div>
                <div className="flex-1 min-h-0 overflow-auto p-4 flex">
                  <WindowGroup root={docked} className="m-auto" />
                </div>
              </div>
            ) : (
            <div
              data-testid="sp-editor-stage"
              className="flex-1 min-h-0 bg-base p-6 flex items-center justify-center overflow-y-auto"
            >
              <div className="w-full max-w-[520px] rounded-[10px] border border-hairline bg-surface p-5 flex flex-col gap-4">
                <div className="flex items-start justify-between gap-3">
                  <div className="min-w-0">
                    <h2 className="text-[16px] font-semibold text-ink truncate">{activeSlot.name}</h2>
                    <p className="text-[12px] text-ink-dim truncate">{activeSlot.vendor}</p>
                  </div>
                  <div className="flex flex-col items-end gap-1 shrink-0">
                    <StateDot state={slotTone(activeSlot)} />
                    <span className="font-mono text-[10px] text-ink-dim">
                      {activeSlot.editorOpen ? "Editor window open" : "Editor closed"}
                    </span>
                  </div>
                </div>

                <div className="grid grid-cols-2 gap-2 font-mono text-[11px]">
                  <div className="p-2.5 rounded-[6px] border border-hairline bg-base">
                    <div className="text-[10px] text-ink-dim">Platform</div>
                    <div className="text-ink mt-0.5">
                      {activeSlot.platform === "windows"
                        ? "Windows VST3 (Wine)"
                        : activeSlot.platform === "native"
                          ? "Native VST3"
                          : "Not installed"}
                    </div>
                  </div>
                  <div className="p-2.5 rounded-[6px] border border-hairline bg-base">
                    <div className="text-[10px] text-ink-dim">Rack Latency</div>
                    <div className="text-ink mt-0.5">
                      {rack.latencySamples !== null
                        ? `${rack.latencySamples} smp (${latencyMs} ms)`
                        : "—"}
                    </div>
                    {rack.pipelined && (
                      <div className="text-[10px] text-warn mt-0.5">Pipelined (+1 block)</div>
                    )}
                    {rack.overDryLimit && (
                      <div className="text-[10px] text-fault mt-0.5">Exceeds dry-delay limit</div>
                    )}
                  </div>
                  <div className="p-2.5 rounded-[6px] border border-hairline bg-base">
                    <div className="text-[10px] text-ink-dim">Sidechain</div>
                    <div className="text-ink mt-0.5">
                      {activeSlot.sidechainLabel ??
                        (activeSlot.sidechainCapable ? "None" : "Not supported")}
                    </div>
                  </div>
                  <div className="p-2.5 rounded-[6px] border border-hairline bg-base">
                    <div className="text-[10px] text-ink-dim">Last Preview Capture</div>
                    <div className="text-ink mt-0.5">
                      {formatPreviewAge(activeSlot.previewCapturedAtMs)}
                    </div>
                  </div>
                </div>

                <div className="flex flex-wrap items-center justify-between gap-2 pt-1 border-t border-hairline">
                  <span className="text-[11px] text-ink-dim">
                    The editor shows here, or as its own window on macOS.
                  </span>
                  <div className="flex items-center gap-2">
                    {rack.restartFailed && !disabled && (
                      <Button
                        size="md"
                        variant="warn"
                        onClick={() => void store.retryRackRestart(rack.id)}
                      >
                        <RotateCcw className="w-3.5 h-3.5" />
                        <span>Retry restart</span>
                      </Button>
                    )}
                    {rack.state === "not-loaded" && loadedCount > 0 && !disabled && (
                      <Button
                        size="md"
                        variant="outline"
                        onClick={() => void store.loadRack(rack.id)}
                      >
                        Load rack
                      </Button>
                    )}
                    <Button
                      size="md"
                      variant={activeSlot.editorOpen ? "outline" : "primary"}
                      disabled={disabled || activeSlot.state === "missing"}
                      onClick={() =>
                        void (activeSlot.editorOpen
                          ? store.closeEditor(rack.id, activeSlot.id)
                          : store.openEditor(rack.id, activeSlot.id))
                      }
                    >
                      <ExternalLink className="w-3.5 h-3.5" />
                      <span>{activeSlot.editorOpen ? "Close Editor" : "Open Editor"}</span>
                    </Button>
                  </div>
                </div>
              </div>
            </div>
            )}
          </>
        ) : (
          <div className="flex-1 flex flex-col items-center justify-center gap-3 text-ink-dim">
            <span className="text-[13px]">Select a plug-in slot or add one to {rack.name}.</span>
            {!disabled && (
              <Button
                size="md"
                variant="primary"
                onClick={() => store.setOverlay({ kind: "plugin-picker", rackId: rack.id })}
              >
                Add plug-in
              </Button>
            )}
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
          disabled={disabled}
          onClick={() => store.setOverlay({ kind: "route", rackId: rack.id })}
          className={cn(
            "w-full h-6 px-1.5 rounded-[5px] border font-mono text-[11px] cursor-pointer truncate disabled:opacity-50",
            !rack.routeFits
              ? "bg-warn-tint border-warn text-warn"
              : "bg-base border-hairline text-ink hover:bg-hover-fill"
          )}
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
            onDragLive={(db) => store.setRackGainLive(rack.id, db)}
            onCommit={(db) => void store.setRackGain(rack.id, db)}
          />
        </div>
        <Toggle
          tone="warn"
          disabled={disabled}
          pressed={rack.muted}
          onPressedChange={() => void store.toggleRackMute(rack.id)}
          className="w-full"
        >
          Mute
        </Toggle>
      </aside>

      {/* 5. Hot Plug-ins Rail (176 px) */}
      <aside
        style={{ width: SP_LAYOUT.RACK_HOT_RAIL }}
        className="shrink-0 rounded-[10px] border border-hairline bg-surface p-2 flex flex-col justify-between gap-1.5 overflow-hidden"
      >
        <div className="flex items-center justify-between px-0.5 shrink-0">
          <span className="text-[12px] font-semibold text-ink">Hot plug-ins</span>
          <span className="font-mono text-[10px] text-ink-dim">
            {hotPlugins.length}/{SP_LAYOUT.MAX_HOT_PLUGINS}
          </span>
        </div>

        <div className="flex-1 min-h-0 grid grid-cols-2 grid-rows-6 gap-1 overflow-hidden">
          {hotPlugins.slice(0, SP_LAYOUT.MAX_HOT_PLUGINS).map((pin) => {
            const pRackIdx = racks.findIndex((r) => r.id === pin.rackId);
            const pRack = pRackIdx >= 0 ? racks[pRackIdx] : null;
            const pSlotIdx = pRack ? pRack.slots.findIndex((sl) => sl.id === pin.slotId) : -1;
            const pSlot = pRack && pSlotIdx >= 0 ? pRack.slots[pSlotIdx] : null;
            if (!pRack || !pSlot) return null;
            const active = pRack.id === rack.id && pSlot.id === activeSlot?.id;
            return (
              <div
                key={`${pin.rackId}-${pin.slotId}`}
                onClick={() => store.selectSlot(pin.rackId, pSlotIdx)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    e.stopPropagation();
                    store.selectSlot(pin.rackId, pSlotIdx);
                  }
                }}
                role="button"
                tabIndex={0}
                className={cn(
                  "group relative rounded-[6px] border p-1.5 flex flex-col justify-between cursor-pointer overflow-hidden min-h-0",
                  active
                    ? "border-accent bg-info-tint/30"
                    : "border-hairline bg-base hover:bg-hover-fill"
                )}
              >
                <div className="flex items-center justify-between gap-1">
                  <span className="font-mono text-[9px] text-ink-dim">
                    {String(pRackIdx + 1).padStart(2, "0")}
                  </span>
                  <span
                    className={cn(
                      "w-1.5 h-1.5 rounded-full shrink-0",
                      pSlot.editorOpen
                        ? "bg-info"
                        : pSlot.state === "ready"
                          ? "bg-success"
                          : pSlot.state === "missing" || pSlot.state === "failed"
                            ? "bg-fault"
                            : "bg-ink-faint"
                    )}
                  />
                </div>
                <div className="leading-tight">
                  <div className="text-[10px] font-semibold text-ink truncate">{pSlot.name}</div>
                  <div className="text-[9px] text-ink-dim group-hover:text-ink truncate">
                    {pRack.name}
                  </div>
                </div>
                {!disabled && (
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      void store.togglePinSlot(pin.rackId, pin.slotId);
                    }}
                    aria-label={`Unpin ${pSlot.name}`}
                    className="hidden group-hover:flex absolute top-0.5 right-0.5 w-4 h-4 rounded-full bg-surface border border-hairline items-center justify-center text-ink cursor-pointer"
                  >
                    <X className="w-2.5 h-2.5" />
                  </button>
                )}
              </div>
            );
          })}
        </div>

        <Button
          size="sm"
          variant="outline"
          disabled={disabled || !activeSlot}
          onClick={() => {
            if (activeSlot) void store.togglePinSlot(rack.id, activeSlot.id);
          }}
          className="w-full shrink-0"
        >
          {isPinned ? "Unpin selected" : "+ Pin selected"}
        </Button>
      </aside>
    </div>
  );
}
