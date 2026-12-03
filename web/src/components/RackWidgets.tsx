import * as React from "react";
import {
  spMeterBus,
  spMeterDbToNorm,
  type LiveTelemetry,
  type RackMeterSample,
} from "@/engine/meterBus";
import { faderDbToPos, faderPosToDb, formatDb, SP_LAYOUT, TOKENS } from "@/lib/tokens";
import { cn } from "@/lib/utils";

const RACK_SCALE = [
  { label: "+12", db: 12 },
  { label: "0", db: 0, unity: true },
  { label: "-12", db: -12 },
  { label: "-24", db: -24 },
  { label: "-48", db: -48 },
];

/**
 * GPU-composited neutral meter bars for Superposition racks (In L/R + Out L/R).
 * Uses `scaleY` and `translate3d` (with ResizeObserver-cached height) — zero React re-renders.
 */
export const RackMeter = React.memo(function RackMeter({
  rackId,
  mode = "in-lr",
  mono = false,
  className,
}: {
  rackId: string;
  mode?: "in-lr" | "in-only" | "lr-only";
  mono?: boolean;
  className?: string;
}) {
  const wrapRef = React.useRef<HTMLDivElement>(null);
  const hRef = React.useRef(200);
  const inLRef = React.useRef<HTMLDivElement>(null);
  const inRRef = React.useRef<HTMLDivElement>(null);
  const lRef = React.useRef<HTMLDivElement>(null);
  const rRef = React.useRef<HTMLDivElement>(null);
  const hotLRef = React.useRef<HTMLDivElement>(null);
  const hotRRef = React.useRef<HTMLDivElement>(null);
  const holdLRef = React.useRef<HTMLDivElement>(null);
  const holdRRef = React.useRef<HTMLDivElement>(null);
  const clipLRef = React.useRef<HTMLDivElement>(null);
  const clipRRef = React.useRef<HTMLDivElement>(null);

  React.useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    const measure = () => {
      hRef.current = Math.max(40, el.clientHeight);
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  React.useEffect(() => {
    const sample: RackMeterSample = {
      inLDb: -72,
      inRDb: -72,
      outLDb: -72,
      outRDb: -72,
      holdLDb: -72,
      holdRDb: -72,
      inputClipped: false,
      outputClipped: false,
    };
    const faultNorm = spMeterDbToNorm(SP_LAYOUT.METER_FAULT_DB);

    return spMeterBus.subscribe(() => {
      spMeterBus.read(rackId, sample);
      const h = hRef.current;
      if (inLRef.current) {
        inLRef.current.style.transform = `scaleY(${spMeterDbToNorm(sample.inLDb).toFixed(4)})`;
      }
      if (inRRef.current) {
        inRRef.current.style.transform = `scaleY(${spMeterDbToNorm(sample.inRDb).toFixed(4)})`;
      }
      const nl = spMeterDbToNorm(sample.outLDb);
      const nr = spMeterDbToNorm(sample.outRDb);
      if (lRef.current) lRef.current.style.transform = `scaleY(${Math.min(nl, faultNorm).toFixed(4)})`;
      if (rRef.current) rRef.current.style.transform = `scaleY(${Math.min(nr, faultNorm).toFixed(4)})`;
      if (hotLRef.current) {
        hotLRef.current.style.transform = `scaleY(${(Math.max(0, nl - faultNorm) / (1 - faultNorm)).toFixed(4)})`;
      }
      if (hotRRef.current) {
        hotRRef.current.style.transform = `scaleY(${(Math.max(0, nr - faultNorm) / (1 - faultNorm)).toFixed(4)})`;
      }
      if (holdLRef.current) {
        const hl = spMeterDbToNorm(sample.holdLDb);
        holdLRef.current.style.opacity = hl > 0.02 ? "1" : "0";
        holdLRef.current.style.transform = `translate3d(0, ${((1 - hl) * (h - 2)).toFixed(2)}px, 0)`;
      }
      if (holdRRef.current) {
        const hr = spMeterDbToNorm(sample.holdRDb);
        holdRRef.current.style.opacity = hr > 0.02 ? "1" : "0";
        holdRRef.current.style.transform = `translate3d(0, ${((1 - hr) * (h - 2)).toFixed(2)}px, 0)`;
      }
      if (clipLRef.current) clipLRef.current.style.opacity = sample.outputClipped ? "1" : "0";
      if (clipRRef.current) clipRRef.current.style.opacity = sample.outputClipped ? "1" : "0";
    });
  }, [rackId]);

  const faultPct = spMeterDbToNorm(SP_LAYOUT.METER_FAULT_DB) * 100;

  return (
    <div ref={wrapRef} className={cn("flex items-stretch gap-[2px] h-full min-h-0", className)}>
      {mode === "in-lr" && (
        <div className="relative w-[5px] h-full rounded-[2px] bg-segment-off overflow-hidden">
          <div
            ref={inLRef}
            style={{ transform: "scaleY(0)", transformOrigin: "bottom" }}
            className="absolute inset-0 bg-ink-dim will-change-transform"
          />
        </div>
      )}
      {mode === "in-only" && (
        <>
          <div className={cn("relative h-full rounded-[2px] bg-segment-off overflow-hidden", mono ? "w-[12px]" : "w-[8px]")}>
            <div
              ref={inLRef}
              style={{ transform: "scaleY(0)", transformOrigin: "bottom" }}
              className="absolute inset-0 bg-ink/85 will-change-transform"
            />
          </div>
          {!mono && (
            <div className="relative w-[8px] h-full rounded-[2px] bg-segment-off overflow-hidden">
              <div
                ref={inRRef}
                style={{ transform: "scaleY(0)", transformOrigin: "bottom" }}
                className="absolute inset-0 bg-ink/85 will-change-transform"
              />
            </div>
          )}
        </>
      )}
      {(mode === "in-lr" || mode === "lr-only") && (
        <>
          <div className="relative w-[6px] h-full rounded-[2px] bg-segment-off overflow-hidden">
            <div
              ref={lRef}
              style={{ transform: "scaleY(0)", transformOrigin: "bottom" }}
              className="absolute inset-0 bg-ink/90 will-change-transform"
            />
            <div
              ref={hotLRef}
              style={{ bottom: `${faultPct}%`, height: `${100 - faultPct}%`, transform: "scaleY(0)", transformOrigin: "bottom" }}
              className="absolute inset-x-0 bg-fault will-change-transform"
            />
            <div ref={holdLRef} style={{ top: 0, opacity: 0, transform: "translate3d(0, 0, 0)" }} className="absolute inset-x-0 h-[2px] bg-warn will-change-transform" />
            <div ref={clipLRef} style={{ opacity: 0 }} className="absolute top-0 inset-x-0 h-[3px] bg-fault" />
          </div>
          <div className="relative w-[6px] h-full rounded-[2px] bg-segment-off overflow-hidden">
            <div
              ref={rRef}
              style={{ transform: "scaleY(0)", transformOrigin: "bottom" }}
              className="absolute inset-0 bg-ink/90 will-change-transform"
            />
            <div
              ref={hotRRef}
              style={{ bottom: `${faultPct}%`, height: `${100 - faultPct}%`, transform: "scaleY(0)", transformOrigin: "bottom" }}
              className="absolute inset-x-0 bg-fault will-change-transform"
            />
            <div ref={holdRRef} style={{ top: 0, opacity: 0, transform: "translate3d(0, 0, 0)" }} className="absolute inset-x-0 h-[2px] bg-warn will-change-transform" />
            <div ref={clipRRef} style={{ opacity: 0 }} className="absolute top-0 inset-x-0 h-[3px] bg-fault" />
          </div>
        </>
      )}
    </div>
  );
});

/**
 * Zero-React-commit pointer-capture vertical rack gain fader.
 * Uses GPU-composited `translate3d` during drag and commits to host on release / wheel / keyboard.
 */
export const RackFader = React.memo(function RackFader({
  rackId,
  rackName,
  gainDb,
  muted,
  showScale = false,
  onDragLive,
  onCommit,
}: {
  rackId: string;
  rackName?: string;
  gainDb: number;
  muted: boolean;
  showScale?: boolean;
  onDragLive?: (db: number) => void;
  onCommit: (db: number) => void;
}) {
  const trackRef = React.useRef<HTMLDivElement>(null);
  const capRef = React.useRef<HTMLDivElement>(null);
  const fillRef = React.useRef<HTMLDivElement>(null);
  const labelRef = React.useRef<HTMLSpanElement>(null);
  const travelRef = React.useRef(200);
  const gainDbRef = React.useRef(gainDb);
  const onCommitRef = React.useRef(onCommit);
  React.useLayoutEffect(() => {
    gainDbRef.current = gainDb;
    onCommitRef.current = onCommit;
  });
  const dragRef = React.useRef<{
    pointerId: number;
    startY: number;
    startPos: number;
    startDb: number;
    fine: number;
    lastDb: number;
    h: number;
    onDragLive?: (db: number) => void;
    onCommit: (db: number) => void;
  } | null>(null);

  const apply = React.useCallback((db: number) => {
    const pos = faderDbToPos(db);
    const yPx = (1 - pos) * travelRef.current;
    if (capRef.current) capRef.current.style.transform = `translate3d(-50%, ${yPx.toFixed(2)}px, 0)`;
    if (fillRef.current) fillRef.current.style.transform = `scaleY(${pos.toFixed(4)})`;
    if (labelRef.current) labelRef.current.textContent = formatDb(db);
  }, []);

  React.useEffect(() => {
    const el = trackRef.current;
    if (!el) return;
    const measure = () => {
      travelRef.current = Math.max(40, el.clientHeight - 16);
      if (!dragRef.current) apply(gainDbRef.current);
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [apply]);

  React.useLayoutEffect(() => {
    if (!dragRef.current) apply(gainDb);
  }, [gainDb, apply]);

  React.useEffect(() => {
    const el = trackRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (e.deltaY === 0) return;
      e.preventDefault();
      const step = e.shiftKey ? 0.2 : 1.0;
      const cur = gainDbRef.current;
      const base = Number.isFinite(cur) && cur > -60 ? cur : -60;
      const next = e.deltaY < 0 ? Math.min(12, base + step) : base - step <= -60 ? -Infinity : base - step;
      onCommitRef.current(next);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, []);

  const onPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 && e.pointerType === "mouse") return;
    const el = trackRef.current;
    if (!el) return;
    e.preventDefault();
    el.setPointerCapture?.(e.pointerId);
    const travel = Math.max(40, el.clientHeight - 16);
    travelRef.current = travel;
    dragRef.current = {
      pointerId: e.pointerId,
      startY: e.clientY,
      startPos: faderDbToPos(gainDb),
      startDb: gainDb,
      fine: e.shiftKey ? 0.2 : 1,
      lastDb: gainDb,
      h: travel,
      onDragLive,
      onCommit,
    };
  };

  const onPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const d = dragRef.current;
    if (!d || d.pointerId !== e.pointerId) return;
    e.preventDefault();
    const fine = e.shiftKey ? 0.2 : 1;
    if (fine !== d.fine) {
      d.startPos = faderDbToPos(d.lastDb);
      d.startY = e.clientY;
      d.fine = fine;
    }
    const nextPos = Math.max(0, Math.min(1, d.startPos + ((d.startY - e.clientY) / d.h) * fine));
    const nextDb = faderPosToDb(nextPos);
    d.lastDb = nextDb;
    apply(nextDb);
    d.onDragLive?.(nextDb);
  };

  const onPointerEnd = (e: React.PointerEvent<HTMLDivElement>) => {
    const d = dragRef.current;
    if (!d || d.pointerId !== e.pointerId) return;
    dragRef.current = null;
    try {
      trackRef.current?.releasePointerCapture?.(e.pointerId);
    } catch {
      // ignore
    }
    if (!Object.is(d.lastDb, d.startDb)) {
      d.onCommit(d.lastDb);
    }
    apply(gainDbRef.current);
  };

  const pos = faderDbToPos(gainDb);

  return (
    <div className="flex-1 h-full min-h-0 flex flex-col items-center">
      <div className="relative flex-1 w-full min-h-0 flex items-stretch justify-center gap-0.5">
        {showScale && (
          <div className="relative w-6 shrink-0 pointer-events-none my-[8px]">
            {RACK_SCALE.map((m) => (
              <span
                key={m.label}
                style={{ bottom: `${faderDbToPos(m.db) * 100}%` }}
                className={cn(
                  "absolute right-0.5 translate-y-1/2 font-mono text-[10px] leading-none tabular-nums",
                  m.unity ? "text-ink font-semibold" : "text-ink-dim"
                )}
              >
                {m.label}
              </span>
            ))}
          </div>
        )}
        <div
          ref={trackRef}
          role="slider"
          tabIndex={0}
          aria-orientation="vertical"
          aria-label={`Gain ${rackName ?? rackId}`}
          aria-valuemin={-60}
          aria-valuemax={12}
          aria-valuenow={Number.isFinite(gainDb) && gainDb > -60 ? Math.round(gainDb * 10) / 10 : -60}
          aria-valuetext={formatDb(gainDb)}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerEnd}
          onPointerCancel={onPointerEnd}
          onLostPointerCapture={onPointerEnd}
          onKeyDown={(e) => {
            const cur = Number.isFinite(gainDb) && gainDb > -60 ? gainDb : -60;
            if (e.key === "ArrowUp") {
              e.preventDefault();
              onCommit(Math.min(12, cur + 1));
            } else if (e.key === "ArrowDown") {
              e.preventDefault();
              onCommit(cur - 1 <= -60 ? -Infinity : cur - 1);
            }
          }}
          className="relative flex-1 w-9 min-h-[80px] flex items-center justify-center touch-none cursor-ns-resize"
        >
          <div className="relative w-1.5 h-[calc(100%-16px)] rounded-full rack-well overflow-hidden">
            <div
              style={{ bottom: `${faderDbToPos(0) * 100}%` }}
              className="absolute -left-2 -right-2 h-px bg-ink-dim"
            />
            <div
              ref={fillRef}
              style={{
                transform: `scaleY(${pos.toFixed(4)})`,
                transformOrigin: "bottom",
                backgroundColor: muted ? TOKENS.faint : TOKENS.accent,
              }}
              className="absolute inset-0 opacity-75 pointer-events-none will-change-transform"
            />
          </div>
          <div
            ref={capRef}
            style={{ top: 0, transform: `translate3d(-50%, ${((1 - pos) * 200).toFixed(2)}px, 0)` }}
            className="absolute left-1/2 w-[28px] h-[16px] rounded-[3px] fader-cap flex items-center justify-center pointer-events-none will-change-transform"
          >
            <span className={cn("w-[18px] h-[1.5px] rounded-full", muted ? "bg-ink-dim" : "bg-ink")} />
          </div>
        </div>
      </div>
      <span
        ref={labelRef}
        className={cn(
          "mt-1 font-mono text-[11px] leading-none tabular-nums",
          muted ? "text-ink-dim" : "text-ink"
        )}
      >
        {formatDb(gainDb)}
      </span>
    </div>
  );
});

/** 12-bar live Callback Load canvas (redraws ONLY when callbackVersion increments). */
export function CallbackLoadBars() {
  const canvasRef = React.useRef<HTMLCanvasElement>(null);

  React.useEffect(() => {
    let lastVer = -1;
    const draw = () => {
      if (spMeterBus.callbackVersion === lastVer) return;
      lastVer = spMeterBus.callbackVersion;
      const c = canvasRef.current;
      if (!c) return;
      const ctx = c.getContext("2d");
      if (!ctx) return;
      const dpr = Math.min(2, window.devicePixelRatio || 1);
      const w = 72;
      const h = 20;
      if (c.width !== w * dpr || c.height !== h * dpr) {
        c.width = w * dpr;
        c.height = h * dpr;
      }
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, w, h);

      const bars = spMeterBus.callbackLoadBars;
      const bw = 4;
      const gap = 2;
      for (let i = 0; i < bars.length; i++) {
        const pct = bars[i];
        const x = i * (bw + gap);
        ctx.fillStyle = TOKENS.segmentOff;
        ctx.fillRect(x, 0, bw, h);
        if (pct > 0) {
          const bh = Math.max(2, Math.round((pct / 100) * h));
          ctx.fillStyle = pct >= 90 ? TOKENS.warn : TOKENS.text;
          ctx.fillRect(x, h - bh, bw, bh);
        }
      }
    };
    draw();
    return spMeterBus.subscribe(draw);
  }, []);

  return <canvas ref={canvasRef} style={{ width: 72, height: 20 }} className="block shrink-0" />;
}

/**
 * Isolated CPU load & deadline miss readout subscribed to spMeterBus so 30 Hz meter ticks
 * never trigger TopBar or App re-renders.
 */
export const EngineTelemetryReadout = React.memo(function EngineTelemetryReadout({
  fallbackOnline,
  fallbackCpuLoad,
  fallbackMisses,
}: {
  fallbackOnline: boolean;
  fallbackCpuLoad: number | null;
  fallbackMisses: number | null;
}) {
  const [live, setLive] = React.useState<LiveTelemetry>(() => spMeterBus.getTelemetry());

  React.useEffect(() => {
    setLive(spMeterBus.getTelemetry());
    return spMeterBus.subscribeTelemetry(setLive);
  }, []);

  const online = live.online || fallbackOnline;
  const cpuLoad = live.online ? live.cpuLoad : fallbackCpuLoad;
  const misses = live.online ? live.deadlineMisses : fallbackMisses;

  if (!online) {
    return <span>—% · — miss</span>;
  }
  const cpuText = cpuLoad === null ? "—" : `${Math.round(cpuLoad * 100)}`;
  const missText = misses === null ? "—" : String(misses);
  return (
    <span>
      {cpuText}% · {missText} miss
    </span>
  );
});
