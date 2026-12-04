import * as React from "react";
import { Plus, SlidersHorizontal } from "lucide-react";
import { RackFader, RackMeter } from "@/components/RackWidgets";
import { Button, Toggle } from "@/components/ui/primitives";
import type { RackView, SlotState } from "@/engine/hostApi";
import { useSpState, useSpStore } from "@/engine/store";
import { SP_LAYOUT } from "@/lib/tokens";
import { cn } from "@/lib/utils";

function slotDotColor(state: SlotState, editorOpen: boolean): string {
  if (editorOpen) return "bg-info";
  if (state === "ready") return "bg-success";
  if (state === "missing" || state === "failed") return "bg-fault";
  if (state === "loading" || state === "recovering") return "bg-warn";
  return "bg-ink-faint";
}

const OverviewStrip = React.memo(function OverviewStrip({
  rack,
  rackIndex,
  selected,
  disabled,
}: {
  rack: RackView;
  rackIndex: number;
  selected: boolean;
  disabled: boolean;
}) {
  const store = useSpStore();
  const loadedCount = rack.slots.length;
  const readyCount = rack.slots.filter((s) => s.state === "ready").length;
  const routeWarning = !rack.routeFits;

  return (
    <div
      style={{ width: SP_LAYOUT.OVERVIEW_STRIP }}
      data-testid={`sp-strip-${rack.id}`}
      onClick={() => store.selectRack(rack.id)}
      onDoubleClick={() => store.selectRack(rack.id, true)}
      className={cn(
        "relative shrink-0 h-full min-h-0 rounded-[10px] border bg-surface p-1.5 flex flex-col gap-1.5 overflow-hidden",
        selected ? "border-2 border-accent" : "border-hairline"
      )}
    >
      {/* 1. Header */}
      <div className="flex items-center gap-1 min-w-0 shrink-0">
        <span className="font-mono text-[11px] text-ink-dim tabular-nums shrink-0">
          {String(rackIndex + 1).padStart(2, "0")}
        </span>
        <span className="text-[12.5px] font-semibold text-ink truncate" title={rack.name}>
          {rack.name}
        </span>
      </div>

      {/* 2. Route chips */}
      <div className="grid grid-cols-2 gap-1 shrink-0">
        <button
          type="button"
          title={rack.inputLabel}
          disabled={disabled}
          onClick={(e) => {
            e.stopPropagation();
            store.setOverlay({ kind: "route", rackId: rack.id });
          }}
          className={cn(
            "h-[22px] px-0.5 rounded-[4px] border font-mono text-[10px] tracking-tight truncate cursor-pointer disabled:opacity-50 text-center",
            routeWarning
              ? "bg-warn-tint border-warn text-warn"
              : "bg-base border-hairline text-ink-dim hover:bg-hover-fill hover:text-ink"
          )}
        >
          {rack.inputLabel}
        </button>
        <button
          type="button"
          title={rack.outputLabel}
          disabled={disabled}
          onClick={(e) => {
            e.stopPropagation();
            store.setOverlay({ kind: "route", rackId: rack.id });
          }}
          className={cn(
            "h-[22px] px-0.5 rounded-[4px] border font-mono text-[10px] tracking-tight truncate cursor-pointer disabled:opacity-50 text-center",
            routeWarning
              ? "bg-warn-tint border-warn text-warn"
              : "bg-base border-hairline text-ink-dim hover:bg-hover-fill hover:text-ink"
          )}
        >
          {rack.outputLabel}
        </button>
      </div>

      {/* 3. Eight uniform 28 px slot rows (leaves >= 300 px for fader at 982 px) */}
      <div className="flex flex-col gap-[3px] shrink-0 relative">
        {Array.from({ length: SP_LAYOUT.SLOT_COUNT }, (_, i) => {
          const sl = rack.slots[i];
          if (!sl) {
            const isFirstEmpty = i === loadedCount;
            return (
              <button
                key={`empty-${i}`}
                type="button"
                disabled={disabled}
                aria-label={`Add plug-in to slot ${i + 1}`}
                onClick={(e) => {
                  e.stopPropagation();
                  store.setOverlay({ kind: "plugin-picker", rackId: rack.id });
                }}
                className={cn(
                  "h-[28px] w-full rounded-[5px] border border-dashed px-1.5 flex items-center justify-center gap-1 text-[10px] cursor-pointer disabled:opacity-40",
                  isFirstEmpty
                    ? "border-ink-faint text-ink-dim hover:bg-hover-fill hover:text-ink"
                    : "border-hairline text-transparent hover:border-ink-faint"
                )}
              >
                {isFirstEmpty && (
                  <>
                    <Plus className="w-3 h-3" />
                    <span>Add plug-in</span>
                  </>
                )}
              </button>
            );
          }
          const dotColor = slotDotColor(sl.state, sl.editorOpen);
          return (
            <button
              key={sl.id}
              type="button"
              title={`${sl.name} (${sl.vendor}) · ${sl.editorOpen ? "Editor open" : sl.state}`}
              onClick={(e) => {
                e.stopPropagation();
                store.selectSlot(rack.id, i, true);
              }}
              className="group h-[28px] w-full rounded-[5px] border border-hairline bg-base hover:bg-hover-fill px-1.5 flex items-center gap-1.5 cursor-pointer text-left min-w-0"
            >
              <span className="font-mono text-[9px] text-ink-dim shrink-0 w-3 text-center">
                {sl.platform === "windows" ? "W" : sl.platform === "native" ? "N" : "?"}
              </span>
              <span
                className={cn(
                  "text-[11px] font-medium truncate flex-1",
                  sl.bypassed ? "text-ink-dim group-hover:text-ink" : "text-ink"
                )}
              >
                {sl.name}
              </span>
              <span className={cn("w-1.5 h-1.5 rounded-full shrink-0", dotColor)} />
            </button>
          );
        })}
      </div>

      {/* 4. Meters (in, L, R) beside vertical gain fader */}
      <div className="flex-1 min-h-0 flex items-stretch justify-center gap-1.5 pt-1">
        <RackMeter rackId={rack.id} mode="in-lr" className="pb-4" />
        <RackFader
          rackId={rack.id}
          rackName={rack.name}
          gainDb={rack.gainDb}
          muted={rack.muted}
          onDragLive={(db) => store.setRackGainLive(rack.id, db)}
          onCommit={(db) => void store.setRackGain(rack.id, db)}
        />
      </div>

      {/* 5. Mute + Bypass */}
      <div className="grid grid-cols-2 gap-1 shrink-0">
        <Toggle
          tone="warn"
          disabled={disabled}
          pressed={rack.muted}
          onPressedChange={() => void store.toggleRackMute(rack.id)}
          onClick={(e) => e.stopPropagation()}
        >
          Mute
        </Toggle>
        <Toggle
          tone="info"
          disabled={disabled}
          pressed={rack.bypassed}
          onPressedChange={() => void store.toggleRackBypass(rack.id)}
          onClick={(e) => e.stopPropagation()}
        >
          Byp
        </Toggle>
      </div>

      {/* 6. Rack state footer */}
      <div className="flex items-center justify-between font-mono text-[11px] text-ink-dim shrink-0 px-0.5">
        <span>
          {rack.state === "failed"
            ? "failed"
            : rack.state === "recovering"
              ? "recovering"
              : `${readyCount}/${loadedCount} ready`}
        </span>
        {rack.muted && <span className="text-warn font-semibold">muted</span>}
      </div>
    </div>
  );
});

/** Overview Mode: 184 px Page Rail + 124 px Rack Strips (13 fit across 1920 px, zero vertical scroll). */
export function OverviewView() {
  const store = useSpStore();
  const syncState = useSpState((s) => s.syncState);
  const mode = useSpState((s) => s.mode);
  const connectionError = useSpState((s) => s.connectionError);
  const snapshot = useSpState((s) => s.snapshot);
  const activePageId = useSpState((s) => s.activePageId);
  const selectedRackId = useSpState((s) => s.selectedRackId);

  const racks = snapshot?.racks ?? [];
  const pages = snapshot?.pages ?? [];
  const disabled = syncState !== "ready" || mode === "demo";

  const activePage = activePageId ? pages.find((p) => p.id === activePageId) : null;
  const visibleRacks = activePage
    ? racks.filter((r) => activePage.rackIds.includes(r.id))
    : racks;

  const scrollerRef = React.useRef<HTMLDivElement>(null);
  const [overflowState, setOverflowState] = React.useState({ left: false, right: false });

  React.useEffect(() => {
    const el = scrollerRef.current;
    if (!el) return;
    const check = () => {
      const left = el.scrollLeft > 4;
      const right = el.scrollLeft + el.clientWidth < el.scrollWidth - 4;
      setOverflowState((prev) =>
        prev.left === left && prev.right === right ? prev : { left, right }
      );
    };
    check();
    const ro = new ResizeObserver(check);
    ro.observe(el);
    el.addEventListener("scroll", check, { passive: true });
    return () => {
      ro.disconnect();
      el.removeEventListener("scroll", check);
    };
  }, [visibleRacks.length]);

  if (!snapshot) {
    return (
      <div
        data-testid="sp-overview-loading"
        className="flex-1 flex flex-col items-center justify-center gap-3 text-ink-dim px-4"
      >
        {syncState === "error" ? (
          <>
            <span className="text-[13px] font-medium text-fault">
              Unable to reach Superposition host
            </span>
            <span className="font-mono text-[11px] text-ink-dim max-w-[480px] text-center">
              {connectionError}
            </span>
            <Button size="md" variant="primary" onClick={() => void store.hydrate()}>
              Retry connection
            </Button>
          </>
        ) : (
          <span className="text-[13px]">Loading session from host…</span>
        )}
      </div>
    );
  }

  const hasOverflow = overflowState.left || overflowState.right;

  return (
    <div data-testid="sp-overview" className="flex-1 min-h-0 px-3 pt-2 flex items-stretch gap-2 overflow-hidden">
      {/* Page Rail (184 px) */}
      <aside
        style={{ width: SP_LAYOUT.PAGE_RAIL }}
        className="shrink-0 rounded-[10px] border border-hairline bg-surface p-2 flex flex-col justify-between gap-2 overflow-hidden"
      >
        <div className="flex flex-col gap-1 overflow-y-auto min-h-0">
          <button
            type="button"
            onClick={() => store.setActivePage(null)}
            className={cn(
              "h-8 px-2.5 rounded-[6px] flex items-center justify-between text-[12.5px] font-medium cursor-pointer",
              activePageId === null
                ? "bg-accent text-accent-ink font-semibold"
                : "text-ink hover:bg-hover-fill"
            )}
          >
            <span>All racks</span>
            <span className="font-mono text-[11px] opacity-80">{racks.length}</span>
          </button>

          <div className="h-px bg-hairline my-1" />

          {pages.map((pg, idx) => {
            const active = activePageId === pg.id;
            return (
              <div
                key={pg.id}
                className={cn(
                  "group rounded-[6px] flex items-center gap-1 pr-1",
                  active
                    ? "bg-accent text-accent-ink font-semibold"
                    : "text-ink hover:bg-hover-fill"
                )}
              >
                <button
                  type="button"
                  onClick={() => store.setActivePage(pg.id)}
                  className="flex-1 min-w-0 px-2.5 py-1.5 flex flex-col gap-1 text-left cursor-pointer"
                >
                  <div className="flex items-center justify-between gap-1">
                    <span className="text-[12.5px] truncate">
                      <span className="font-mono text-[11px] opacity-75 mr-1">{idx + 1}</span>
                      {pg.name}
                    </span>
                    <span className="font-mono text-[11px] opacity-75">{pg.rackIds.length}</span>
                  </div>
                  <div className="flex items-end gap-[2px] h-1.5">
                    {pg.rackIds.map((rid) => (
                      <span
                        key={rid}
                        className={cn(
                          "w-1.5 h-full rounded-[1px]",
                          active ? "bg-accent-ink/70" : "bg-ink-faint"
                        )}
                      />
                    ))}
                  </div>
                </button>
                {!disabled && (
                  <button
                    type="button"
                    aria-label={`Edit page ${pg.name}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      store.setOverlay({ kind: "page-editor", pageId: pg.id });
                    }}
                    className={cn(
                      "h-6 w-6 rounded-[4px] flex items-center justify-center opacity-0 group-hover:opacity-100 focus-visible:opacity-100 cursor-pointer shrink-0",
                      active ? "hover:bg-black/20 text-accent-ink" : "hover:bg-base text-ink-dim hover:text-ink"
                    )}
                  >
                    <SlidersHorizontal className="w-3 h-3" />
                  </button>
                )}
              </div>
            );
          })}
        </div>

        <div className="flex flex-col gap-1.5 shrink-0">
          <button
            type="button"
            disabled={disabled}
            onClick={() => void store.addPage()}
            className="h-7 rounded-[6px] border border-hairline bg-base text-[11.5px] text-ink-dim hover:bg-hover-fill hover:text-ink disabled:opacity-40 cursor-pointer"
          >
            + Add page
          </button>
          <button
            type="button"
            disabled={disabled}
            onClick={() => void store.addRack()}
            className="h-8 rounded-[6px] border border-dashed border-ink-faint text-[12px] text-ink-dim hover:bg-hover-fill hover:text-ink disabled:opacity-40 cursor-pointer"
          >
            + Add rack
          </button>
        </div>
      </aside>

      {/* Horizontal Strip Filmstrip (zero vertical scroll) */}
      <div className="flex-1 min-w-0 h-full flex flex-col gap-1.5 overflow-hidden">
        {hasOverflow && (
          <div className="h-7 shrink-0 px-2 rounded-[6px] border border-hairline bg-surface flex items-center justify-between gap-2">
            <span className="font-mono text-[11px] text-ink-dim">
              {visibleRacks.length} racks
            </span>
            <div className="flex items-center gap-1">
              <button
                type="button"
                disabled={!overflowState.left}
                onClick={() => scrollerRef.current?.scrollBy({ left: -390, behavior: "instant" })}
                aria-label="Scroll left for previous racks"
                className="h-6 px-2 rounded-[4px] border border-hairline bg-base text-[11px] font-medium text-ink hover:bg-hover-fill disabled:opacity-40 disabled:cursor-default cursor-pointer"
              >
                ← Prev racks
              </button>
              <button
                type="button"
                disabled={!overflowState.right}
                onClick={() => scrollerRef.current?.scrollBy({ left: 390, behavior: "instant" })}
                aria-label="Scroll right for more racks"
                className="h-6 px-2 rounded-[4px] border border-accent bg-info-tint text-[11px] font-semibold text-ink hover:bg-hover-fill disabled:opacity-40 disabled:cursor-default cursor-pointer"
              >
                More racks →
              </button>
            </div>
          </div>
        )}
        <div
          ref={scrollerRef}
          className="flex-1 min-h-0 flex items-stretch gap-[6px] overflow-x-auto overflow-y-hidden pb-0.5"
        >
          {visibleRacks.length === 0 ? (
            <div className="flex-1 rounded-[10px] border border-dashed border-hairline bg-surface/40 flex flex-col items-center justify-center gap-3 text-ink-dim">
              <span className="text-[13px]">
                {activePage
                  ? `No racks assigned to "${activePage.name}".`
                  : "No racks in this session yet."}
              </span>
              {!disabled && (
                <Button size="md" variant="primary" onClick={() => void store.addRack()}>
                  + Add rack
                </Button>
              )}
            </div>
          ) : (
            visibleRacks.map((rack) => {
              const globalIdx = racks.findIndex((r) => r.id === rack.id);
              return (
                <OverviewStrip
                  key={rack.id}
                  rack={rack}
                  rackIndex={globalIdx >= 0 ? globalIdx : 0}
                  selected={rack.id === selectedRackId}
                  disabled={disabled}
                />
              );
            })
          )}
        </div>
      </div>
    </div>
  );
}
