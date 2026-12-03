/**
 * Zero-React-re-render Meter & Callback Load Bus for Superposition.
 * - Pre-allocated Float32Arrays for rack In L/R & Out L/R meters + 12-bar callback load history.
 * - Single global rAF loop with idle gating and visibilitychange pause/resume.
 * - CallbackLoadBars dirty version counter so it only redraws when data changes (~4 Hz).
 */

const MAX_RACKS = 64;
const PEAK_HOLD_MS = 1500;
const FALL_DB_PER_SEC = 20;

export interface RackMeterSample {
  inLDb: number;
  inRDb: number;
  outLDb: number;
  outRDb: number;
  holdLDb: number;
  holdRDb: number;
}

type DrawFn = (nowMs: number) => void;

class SpMeterBus {
  private slots = new Map<string, number>();
  private count = 0;

  private inLTarget = new Float32Array(MAX_RACKS).fill(-72);
  private inRTarget = new Float32Array(MAX_RACKS).fill(-72);
  private lTarget = new Float32Array(MAX_RACKS).fill(-72);
  private rTarget = new Float32Array(MAX_RACKS).fill(-72);
  private inLDisp = new Float32Array(MAX_RACKS).fill(-72);
  private inRDisp = new Float32Array(MAX_RACKS).fill(-72);
  private lDisp = new Float32Array(MAX_RACKS).fill(-72);
  private rDisp = new Float32Array(MAX_RACKS).fill(-72);
  private lHold = new Float32Array(MAX_RACKS).fill(-72);
  private rHold = new Float32Array(MAX_RACKS).fill(-72);
  private lHoldUntil = new Float64Array(MAX_RACKS);
  private rHoldUntil = new Float64Array(MAX_RACKS);

  /** 12 recent callback-load percentages (contract ui-design.md §7). */
  readonly callbackLoadBars = new Float32Array([14, 16, 15, 18, 22, 17, 15, 19, 24, 18, 16, 17]);
  callbackVersion = 1;

  private listeners = new Set<DrawFn>();
  private rafId: number | null = null;
  private lastMs = 0;
  private dirty = false;
  private demoTimer: number | null = null;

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

  push(rackId: string, inLDb: number, inRDb: number, outLDb: number, outRDb: number): void {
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
    this.dirty = true;
    this.ensureLoop();
  }

  read(rackId: string, out: RackMeterSample): RackMeterSample {
    const s = this.slots.get(rackId);
    if (s === undefined) {
      out.inLDb = -72;
      out.inRDb = -72;
      out.outLDb = -72;
      out.outRDb = -72;
      out.holdLDb = -72;
      out.holdRDb = -72;
      return out;
    }
    out.inLDb = this.inLDisp[s];
    out.inRDb = this.inRDisp[s];
    out.outLDb = this.lDisp[s];
    out.outRDb = this.rDisp[s];
    out.holdLDb = this.lHold[s];
    out.holdRDb = this.rHold[s];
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

  startDemo(
    getRackIds: () => string[],
    getRackState: (id: string) => { muted: boolean; gainDb: number; online: boolean }
  ): void {
    if (this.demoTimer !== null) return;
    let phase = 0;
    let loadTick = 0;
    let silencePushed = false;
    const step = () => {
      if (typeof document !== "undefined" && document.hidden) return;
      phase += 0.16;
      loadTick++;
      const rackIds = getRackIds();
      let anyOnline = false;
      for (let i = 0; i < rackIds.length; i++) {
        const id = rackIds[i];
        const st = getRackState(id);
        if (!st.online) continue;
        anyOnline = true;
        silencePushed = false;
        const rawInL = -16 + Math.sin(phase * 1.3 + i * 0.9) * 9 + Math.cos(phase * 2.7 + i) * 3.5;
        const rawInR = rawInL + Math.sin(phase * 1.9 + i) * 1.2;
        if (st.muted || !Number.isFinite(st.gainDb)) {
          this.push(id, rawInL, rawInR, -72, -72);
        } else {
          const outL = Math.min(-0.6, rawInL + st.gainDb * 0.5);
          const outR = Math.min(-0.8, outL + Math.sin(phase * 2.1 + i) * 1.4);
          this.push(id, rawInL, rawInR, outL, outR);
        }
      }
      if (!anyOnline && !silencePushed) {
        // Push silence once when engine goes offline so ballistics decay cleanly and the rAF loop idles
        silencePushed = true;
        for (let i = 0; i < rackIds.length; i++) {
          this.push(rackIds[i], -72, -72, -72, -72);
        }
      }
      if (anyOnline && loadTick % 8 === 0) {
        for (let b = 0; b < 11; b++) this.callbackLoadBars[b] = this.callbackLoadBars[b + 1];
        this.callbackLoadBars[11] = Math.max(
          8,
          Math.min(96, 17 + Math.sin(phase * 0.6) * 8 + (loadTick % 32 === 0 ? 18 : 0))
        );
        this.callbackVersion++;
        this.dirty = true;
      }
    };
    step();
    this.demoTimer = window.setInterval(step, 33);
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
        // Keep loop alive while peak hold is waiting to expire OR decaying
        anyMoving = true;
      }
      if (this.rHold[i] > this.rDisp[i] + 0.05) {
        if (now > this.rHoldUntil[i]) {
          this.rHold[i] = Math.max(this.rDisp[i], this.rHold[i] - fall * 0.7);
        }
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
