import * as React from "react";
import { Plus } from "lucide-react";
import { PluginThumb, RackFader, RackMeter } from "@/components/RackWidgets";
import { Toggle } from "@/components/ui/primitives";
import { spStore, useSpState } from "@/engine/store";
import type { PluginSlot, Rack } from "@/engine/types";
import { SP_LAYOUT } from "@/lib/tokens";
import { cn } from "@/lib/utils";

const OverviewStrip = React.memo(function OverviewStrip({
  rack,
  selected,
}: {
  rack: Rack;
  selected: boolean;
}) {
  const [hoveredSlot, setHoveredSlot] = React.useState<PluginSlot | null>(null);
  const loadedCount = rack.slots.filter(Boolean).length;
  const readyCount = rack.slots.filter((s) => s && (s.state === "ready" || s.state === "editor-open")).length;
  const firstEmptyIdx = rack.slots.findIndex((s) => s === null);

  return (
    <div
      style={{ width: SP_LAYOUT.OVERVIEW_STRIP }}
      data-testid={`sp-strip-${rack.id}`}
      onClick={() => spStore.selectRack(rack.id)}
      className={cn(
        "relative shrink-0 h-full min-h-0 rounded-[10px] border bg-surface p-1.5 flex flex-col gap-1.5 overflow-hidden",
        selected ? "border-2 border-accent" : "border-hairline"
      )}
    >
      {/* 1. Header */}
      <div className="flex items-center gap-1 min-w-0 shrink-0">
        <span className="font-mono text-[11px] text-ink-dim tabular-nums shrink-0">
          {String(rack.index).padStart(2, "0")}
        </span>
        <span className="text-[12.5px] font-semibold text-ink truncate">{rack.name}</span>
      </div>

      {/* 2. Route chips */}
      <div className="grid grid-cols-2 gap-1 shrink-0">
        <button
          type="button"
          title={rack.inputLabel}
          onClick={(e) => {
            e.stopPropagation();
            spStore.setOverlay({ kind: "route", rackId: rack.id });
          }}
          className={cn(
            "h-[22px] px-0 rounded-[4px] border font-mono text-[10px] tracking-tight truncate cursor-pointer text-center",
            rack.routeWarning
              ? "bg-warn-tint border-warn text-warn"
              : "bg-base border-hairline text-ink-dim hover:bg-hover-fill hover:text-ink"
          )}
        >
          {rack.inputLabel}
        </button>
        <button
          type="button"
          title={rack.outputLabel}
          onClick={(e) => {
            e.stopPropagation();
            spStore.setOverlay({ kind: "route", rackId: rack.id });
          }}
          className={cn(
            "h-[22px] px-0 rounded-[4px] border font-mono text-[10px] tracking-tight truncate cursor-pointer text-center",
            rack.routeWarning
              ? "bg-warn-tint border-warn text-warn"
              : "bg-base border-hairline text-ink-dim hover:bg-hover-fill hover:text-ink"
          )}
        >
          {rack.outputLabel}
        </button>
      </div>

      {/* 3. Eight uniform 28 px slot rows (leaves >= 300 px for fader at 982 px!) */}
      <div className="flex flex-col gap-[3px] shrink-0 relative">
        {rack.slots.map((sl, i) => {
          if (!sl) {
            const isFirstEmpty = i === firstEmptyIdx;
            return (
              <button
                key={i}
                type="button"
                aria-label={`Add plug-in to slot ${i + 1}`}
                onClick={(e) => {
                  e.stopPropagation();
                  spStore.setOverlay({ kind: "plugin-picker", rackId: rack.id, slotIndex: i });
                }}
                className={cn(
                  "h-[28px] w-full rounded-[5px] border border-dashed px-1.5 flex items-center justify-center gap-1 text-[10px] cursor-pointer",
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
          const dotColor =
            sl.state === "ready"
              ? "bg-success"
              : sl.state === "editor-open"
                ? "bg-info"
                : sl.state === "missing" || sl.state === "failed"
                  ? "bg-fault"
                  : sl.state === "loading" || sl.state === "recovering"
                    ? "bg-warn"
                    : "bg-ink-faint";
          return (
            <button
              key={sl.id}
              type="button"
              onMouseEnter={() => setHoveredSlot(sl)}
              onMouseLeave={() => setHoveredSlot(null)}
              onClick={(e) => {
                e.stopPropagation();
                spStore.openSlot(rack.id, i);
              }}
              className="group h-[28px] w-full rounded-[5px] border border-hairline bg-base hover:bg-hover-fill px-1 flex items-center gap-1.5 cursor-pointer text-left min-w-0"
            >
              <PluginThumb accent={sl.accentHue} name={sl.name} className="w-[24px] h-[16px]" />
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

        {/* Hover preview card for last-captured plug-in picture */}
        {hoveredSlot && (
          <div className="pointer-events-none absolute left-1 right-1 bottom-0 z-20 rounded-[8px] border border-hairline bg-surface p-2 shadow-xl flex flex-col gap-1">
            <PluginThumb accent={hoveredSlot.accentHue} name={hoveredSlot.name} className="w-full h-[46px]" />
            <span className="text-[11px] font-semibold text-ink truncate">{hoveredSlot.name}</span>
            <span className="text-[10px] text-ink-dim truncate">{hoveredSlot.vendor} · {hoveredSlot.previewAge}</span>
          </div>
        )}
      </div>

      {/* 4. Meters (in, L, R) beside vertical gain fader */}
      <div className="flex-1 min-h-0 flex items-stretch justify-center gap-1.5 pt-1">
        <RackMeter rackId={rack.id} mode="in-lr" className="pb-4" />
        <RackFader
          rackId={rack.id}
          rackName={rack.name}
          gainDb={rack.gainDb}
          muted={rack.muted}
          onDragLive={(db) => spStore.setRackGainLive(rack.id, db)}
          onCommit={(db) => spStore.setRackGain(rack.id, db)}
        />
      </div>

      {/* 5. Mute + Bypass */}
      <div className="grid grid-cols-2 gap-1 shrink-0">
        <Toggle
          tone="warn"
          pressed={rack.muted}
          onPressedChange={() => spStore.toggleRackMute(rack.id)}
          onClick={(e) => e.stopPropagation()}
        >
          Mute
        </Toggle>
        <Toggle
          tone="info"
          pressed={rack.bypassed}
          onPressedChange={() => spStore.toggleRackBypass(rack.id)}
          onClick={(e) => e.stopPropagation()}
        >
          Byp
        </Toggle>
      </div>

      {/* 6. Rack state footer */}
      <div className="flex items-center justify-between font-mono text-[11.5px] text-ink-dim shrink-0 px-0.5">
        <span>{readyCount}/{loadedCount} ready</span>
        {rack.muted && <span className="text-warn font-semibold">muted</span>}
      </div>
    </div>
  );
});

/** Overview Mode: 184 px Page Rail + 124 px Rack Strips (13 fit across 1920 px, zero vertical scroll). */
export function OverviewView() {
  const racks = useSpState((s) => s.racks);
  const pages = useSpState((s) => s.pages);
  const activePageId = useSpState((s) => s.activePageId);
  const selectedRackId = useSpState((s) => s.selectedRackId);

  const visibleRacks = activePageId
    ? racks.filter((r) => pages.find((p) => p.id === activePageId)?.rackIds.includes(r.id))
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
            onClick={() => spStore.setActivePage(null)}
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

          {pages.map((pg) => {
            const active = activePageId === pg.id;
            return (
              <button
                key={pg.id}
                type="button"
                onClick={() => spStore.setActivePage(pg.id)}
                className={cn(
                  "px-2.5 py-1.5 rounded-[6px] flex flex-col gap-1 text-left cursor-pointer",
                  active
                    ? "bg-accent text-accent-ink font-semibold"
                    : "text-ink hover:bg-hover-fill"
                )}
              >
                <div className="flex items-center justify-between gap-1">
                  <span className="text-[12.5px] truncate">
                    <span className="font-mono text-[11px] opacity-75 mr-1">{pg.index}</span>
                    {pg.name}
                  </span>
                  <span className="font-mono text-[11px] opacity-75">{pg.rackIds.length}</span>
                </div>
                {/* Compact activity indicator bars per rack */}
                <div className="flex items-end gap-[2px] h-2">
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
            );
          })}
        </div>

        <button
          type="button"
          onClick={() => spStore.addRack()}
          className="h-8 rounded-[6px] border border-dashed border-ink-faint text-[12px] text-ink-dim hover:bg-hover-fill hover:text-ink cursor-pointer shrink-0"
        >
          + Add rack
        </button>
      </aside>

      {/* Horizontal Strip Filmstrip (zero vertical scroll; non-overlapping overflow rail only when racks clip) */}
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
          {visibleRacks.map((rack) => (
            <OverviewStrip key={rack.id} rack={rack} selected={rack.id === selectedRackId} />
          ))}
        </div>
      </div>
    </div>
  );
}
