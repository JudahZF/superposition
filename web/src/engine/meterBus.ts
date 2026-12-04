/**
 * Zero-React-re-render Meter & Telemetry Bus for Superposition.
 * - Pre-allocated Float32Arrays for rack In L/R & Out L/R meters + 12-bar callback load history.
 * - Driven strictly by real `meters` payloads from the host (no synthetic/simulated meters).
 * - Single global rAF loop for meter ballistics with idle gating and visibilitychange pause/resume.
 */
import type { Meters } from "@/engine/hostApi";

const MAX_RACKS = 64;
const PEAK_HOLD_MS = 1500;
const FALL_DB_PER_SEC = 20;
const FLOOR_DB = -72;
const CALLBACK_SAMPLE_INTERVAL_MS = 250;

export interface RackMeterSample {
  inLDb: number;
  inRDb: number;
  outLDb: number;
  outRDb: number;
  holdLDb: number;
  holdRDb: number;
  inputClipped: boolean;
  outputClipped: boolean;
}

export interface LiveTelemetry {
  online: boolean;
  cpuLoad: number | null;
  deadlineMisses: number | null;
}

type DrawFn = (nowMs: number) => void;
type TelemetryFn = (telemetry: LiveTelemetry) => void;

export function linearPeakToDb(peak: number, clipped = false): number {
  if (clipped) return 0;
  if (!Number.isFinite(peak) || peak <= 1e-4) return FLOOR_DB;
  return Math.max(FLOOR_DB, Math.min(6, 20 * Math.log10(peak)));
}

class SpMeterBus {
  private slots = new Map<string, number>();
  private count = 0;

  private inLTarget = new Float32Array(MAX_RACKS).fill(FLOOR_DB);
  private inRTarget = new Float32Array(MAX_RACKS).fill(FLOOR_DB);
  private lTarget = new Float32Array(MAX_RACKS).fill(FLOOR_DB);
  private rTarget = new Float32Array(MAX_RACKS).fill(FLOOR_DB);
  private inLDisp = new Float32Array(MAX_RACKS).fill(FLOOR_DB);
  private inRDisp = new Float32Array(MAX_RACKS).fill(FLOOR_DB);
  private lDisp = new Float32Array(MAX_RACKS).fill(FLOOR_DB);
  private rDisp = new Float32Array(MAX_RACKS).fill(FLOOR_DB);
  private lHold = new Float32Array(MAX_RACKS).fill(FLOOR_DB);
  private rHold = new Float32Array(MAX_RACKS).fill(FLOOR_DB);
  private lHoldUntil = new Float64Array(MAX_RACKS);
  private rHoldUntil = new Float64Array(MAX_RACKS);
  private inClipUntil = new Float64Array(MAX_RACKS);
  private outClipUntil = new Float64Array(MAX_RACKS);

  /** 12 recent callback-load percentages (contract ui-design.md §7). */
  readonly callbackLoadBars = new Float32Array(12);
  callbackVersion = 0;

  private telemetry: LiveTelemetry = { online: false, cpuLoad: null, deadlineMisses: null };
  private telemetryListeners = new Set<TelemetryFn>();
  private lastCallbackBarMs = 0;
  private wasOnline = false;

  private listeners = new Set<DrawFn>();
  private rafId: number | null = null;
  private lastMs = 0;
  private dirty = false;

  constructor() {
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", () => {
        if (document.hidden && this.rafId !== null) {
          cancelAnimationFrame(this.rafId);
          this.rafId = null;
        } else if (!document.hidden && this.listeners.size > 0 && this.rafId === null) {
          this.dirty = true;
          this.ensureLoop();
        }
      });
    }
  }

  slotOf(rackId: string): number {
    let s = this.slots.get(rackId);
    if (s === undefined) {
      s = this.count < MAX_RACKS ? this.count++ : MAX_RACKS - 1;
      this.slots.set(rackId, s);
    }
    return s;
  }

  push(
    rackId: string,
    inLDb: number,
    inRDb: number,
    outLDb: number,
    outRDb: number,
    inputClipped = false,
    outputClipped = false
  ): void {
    const s = this.slotOf(rackId);
    const now = performance.now();
    this.inLTarget[s] = inLDb;
    this.inRTarget[s] = inRDb;
    this.lTarget[s] = outLDb;
    this.rTarget[s] = outRDb;
    if (outLDb >= this.lHold[s]) {
      this.lHold[s] = outLDb;
      this.lHoldUntil[s] = now + PEAK_HOLD_MS;
    }
    if (outRDb >= this.rHold[s]) {
      this.rHold[s] = outRDb;
      this.rHoldUntil[s] = now + PEAK_HOLD_MS;
    }
    if (inputClipped) this.inClipUntil[s] = now + PEAK_HOLD_MS;
    if (outputClipped) this.outClipUntil[s] = now + PEAK_HOLD_MS;
    this.dirty = true;
    this.ensureLoop();
  }

  /** Ingests a real host `meters` response without touching React state. */
  pushHostMeters(meters: Meters): void {
    const now = performance.now();
    if (meters.online) {
      this.wasOnline = true;
      for (const rack of meters.racks) {
        this.push(
          rack.rackId,
          linearPeakToDb(rack.input[0], rack.inputClipped),
          linearPeakToDb(rack.input[1], rack.inputClipped),
          linearPeakToDb(rack.output[0], rack.outputClipped),
          linearPeakToDb(rack.output[1], rack.outputClipped),
          rack.inputClipped,
          rack.outputClipped
        );
      }
      if (meters.cpuLoad !== null && now - this.lastCallbackBarMs >= CALLBACK_SAMPLE_INTERVAL_MS) {
        this.lastCallbackBarMs = now;
        const pct = Math.max(0, Math.min(100, meters.cpuLoad * 100));
        for (let b = 0; b < 11; b++) this.callbackLoadBars[b] = this.callbackLoadBars[b + 1];
        this.callbackLoadBars[11] = pct;
        this.callbackVersion++;
        this.dirty = true;
        this.ensureLoop();
      }
    } else if (this.wasOnline) {
      this.wasOnline = false;
      for (const rackId of this.slots.keys()) {
        this.push(rackId, FLOOR_DB, FLOOR_DB, FLOOR_DB, FLOOR_DB, false, false);
      }
      this.callbackLoadBars.fill(0);
      this.callbackVersion++;
      this.dirty = true;
      this.ensureLoop();
    }

    const prev = this.telemetry;
    const prevPct = prev.cpuLoad === null ? null : Math.round(prev.cpuLoad * 100);
    const nextPct = meters.cpuLoad === null ? null : Math.round(meters.cpuLoad * 100);
    if (
      prev.online !== meters.online ||
      prevPct !== nextPct ||
      prev.deadlineMisses !== meters.deadlineMisses
    ) {
      this.telemetry = {
        online: meters.online,
        cpuLoad: meters.cpuLoad,
        deadlineMisses: meters.deadlineMisses,
      };
      for (const fn of this.telemetryListeners) fn(this.telemetry);
    }
  }

  getTelemetry(): LiveTelemetry {
    return this.telemetry;
  }

  subscribeTelemetry(fn: TelemetryFn): () => void {
    this.telemetryListeners.add(fn);
    return () => this.telemetryListeners.delete(fn);
  }

  reset(): void {
    this.slots.clear();
    this.count = 0;
    this.inLTarget.fill(FLOOR_DB);
    this.inRTarget.fill(FLOOR_DB);
    this.lTarget.fill(FLOOR_DB);
    this.rTarget.fill(FLOOR_DB);
    this.inLDisp.fill(FLOOR_DB);
    this.inRDisp.fill(FLOOR_DB);
    this.lDisp.fill(FLOOR_DB);
    this.rDisp.fill(FLOOR_DB);
    this.lHold.fill(FLOOR_DB);
    this.rHold.fill(FLOOR_DB);
    this.lHoldUntil.fill(0);
    this.rHoldUntil.fill(0);
    this.inClipUntil.fill(0);
    this.outClipUntil.fill(0);
    this.callbackLoadBars.fill(0);
    this.callbackVersion++;
    this.wasOnline = false;
    this.telemetry = { online: false, cpuLoad: null, deadlineMisses: null };
    for (const fn of this.telemetryListeners) fn(this.telemetry);
    this.dirty = true;
    this.ensureLoop();
  }

  read(rackId: string, out: RackMeterSample): RackMeterSample {
    const s = this.slots.get(rackId);
    if (s === undefined) {
      out.inLDb = FLOOR_DB;
      out.inRDb = FLOOR_DB;
      out.outLDb = FLOOR_DB;
      out.outRDb = FLOOR_DB;
      out.holdLDb = FLOOR_DB;
      out.holdRDb = FLOOR_DB;
      out.inputClipped = false;
      out.outputClipped = false;
      return out;
    }
    const now = performance.now();
    out.inLDb = this.inLDisp[s];
    out.inRDb = this.inRDisp[s];
    out.outLDb = this.lDisp[s];
    out.outRDb = this.rDisp[s];
    out.holdLDb = this.lHold[s];
    out.holdRDb = this.rHold[s];
    out.inputClipped = now < this.inClipUntil[s];
    out.outputClipped = now < this.outClipUntil[s];
    return out;
  }

  subscribe(fn: DrawFn): () => void {
    this.listeners.add(fn);
    this.dirty = true;
    this.ensureLoop();
    return () => {
      this.listeners.delete(fn);
      if (this.listeners.size === 0 && this.rafId !== null) {
        cancelAnimationFrame(this.rafId);
        this.rafId = null;
      }
    };
  }

  private ensureLoop(): void {
    if (this.rafId !== null || this.listeners.size === 0) return;
    if (typeof window === "undefined" || (typeof document !== "undefined" && document.hidden)) return;
    this.lastMs = performance.now();
    this.rafId = requestAnimationFrame(this.tick);
  }

  private tick = (now: number): void => {
    this.rafId = null;
    const dt = Math.min(0.1, Math.max(0.001, (now - this.lastMs) / 1000));
    this.lastMs = now;
    const fall = FALL_DB_PER_SEC * dt;

    let anyMoving = this.dirty;
    this.dirty = false;

    const stepVal = (target: number, cur: number) => {
      if (target >= cur) return target;
      const next = Math.max(target, cur - fall);
      if (next > target + 0.05) anyMoving = true;
      return next;
    };

    for (let i = 0; i < this.count; i++) {
      this.inLDisp[i] = stepVal(this.inLTarget[i], this.inLDisp[i]);
      this.inRDisp[i] = stepVal(this.inRTarget[i], this.inRDisp[i]);
      this.lDisp[i] = stepVal(this.lTarget[i], this.lDisp[i]);
      this.rDisp[i] = stepVal(this.rTarget[i], this.rDisp[i]);

      if (this.lHold[i] > this.lDisp[i] + 0.05) {
        if (now > this.lHoldUntil[i]) {
          this.lHold[i] = Math.max(this.lDisp[i], this.lHold[i] - fall * 0.7);
        }
        anyMoving = true;
      }
      if (this.rHold[i] > this.rDisp[i] + 0.05) {
        if (now > this.rHoldUntil[i]) {
          this.rHold[i] = Math.max(this.rDisp[i], this.rHold[i] - fall * 0.7);
        }
        anyMoving = true;
      }
      if (now < this.inClipUntil[i] || now < this.outClipUntil[i]) {
        anyMoving = true;
      }
    }

    for (const fn of this.listeners) fn(now);
    if (anyMoving && this.listeners.size > 0 && (typeof document === "undefined" || !document.hidden)) {
      this.rafId = requestAnimationFrame(this.tick);
    }
  };
}

export const spMeterBus = new SpMeterBus();

export function spMeterDbToNorm(db: number): number {
  if (!Number.isFinite(db) || db <= -60) return 0;
  if (db >= 0) return 1;
  return (db + 60) / 60;
}
