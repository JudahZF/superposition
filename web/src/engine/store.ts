import * as React from "react";
import { useSyncExternalStore } from "react";
import { createDemoSnapshot } from "@/engine/demoSession";
import {
  hostCall,
  HostError,
  type HostMethod,
  type HostParams,
  type HostResult,
  type ParameterChoice,
  type RackChannelRoute,
  type RackView,
  type SceneScope,
  type SidechainSource,
  type Snapshot,
  type TunnelSettings,
} from "@/engine/hostApi";
import { spMeterBus } from "@/engine/meterBus";
import { syncStreamedWindows } from "@/engine/windowStream";
import type {
  ActionResult,
  SetupTab,
  SpOverlay,
  SpScreen,
  StoreState,
} from "@/engine/types";
import { SP_LAYOUT } from "@/lib/tokens";

type Listener = () => void;

export type HostCallTransport = <M extends HostMethod>(
  method: M,
  params?: HostParams<M>
) => Promise<HostResult<M>>;

const METER_POLL_INTERVAL_MS = 33; // ~30 Hz
const GAIN_DRAG_THROTTLE_MS = 50;

function defaultTransport<M extends HostMethod>(
  method: M,
  params?: HostParams<M>
): Promise<HostResult<M>> {
  return (hostCall as HostCallTransport)(method, params);
}

function hasExplicitHostRuntime(): boolean {
  if (typeof window === "undefined") return false;
  const w = window as Window & {
    __TAURI_INTERNALS__?: { invoke?: unknown };
    __SUPERPOSITION_TRANSPORT__?: string;
  };
  return (
    w.__SUPERPOSITION_TRANSPORT__ === "http" ||
    typeof w.__TAURI_INTERNALS__?.invoke === "function"
  );
}

/** True only when a plain browser dev server has no `/api/call` endpoint at all. */
function isMissingHttpEndpoint(error: unknown): boolean {
  if (hasExplicitHostRuntime()) return false;
  if (error instanceof HostError) {
    return /failed with HTTP (404|405|501)\b/.test(error.message);
  }
  return error instanceof TypeError;
}

function errorText(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}

function normalizeGainForHost(gainDb: number): number {
  if (!Number.isFinite(gainDb) || gainDb <= -60) return -120;
  return Math.max(-60, Math.min(12, gainDb));
}

function initialState(): StoreState {
  return {
    mode: "host",
    syncState: "hydrating",
    connectionError: null,
    snapshot: null,
    screen: "overview",
    setupTab: "audio",
    activePageId: null,
    selectedRackId: "",
    selectedSlotIndex: 0,
    overlay: { kind: "none" },
    saving: false,
    scanning: false,
    engineBusy: false,
    localStatus: null,
    localFault: null,
  };
}

export interface StoreOptions {
  transport?: HostCallTransport;
  allowDemoFallback?: boolean;
  autoStart?: boolean;
}

export class SuperpositionStore {
  private state: StoreState = initialState();
  private listeners = new Set<Listener>();
  private transport: HostCallTransport;
  private allowDemoFallback: boolean;

  private lastRevision = -1;
  private snapshotInFlight = false;
  private snapshotQueued = false;
  private metersInFlight = false;
  private pollRafId: number | null = null;
  private lastMeterPollMs = 0;
  private disposed = false;

  private gainThrottleAt = new Map<string, number>();
  private visibilityHandler: (() => void) | null = null;

  constructor(options: StoreOptions = {}) {
    this.transport = options.transport ?? defaultTransport;
    this.allowDemoFallback =
      options.allowDemoFallback ?? (!options.transport && !hasExplicitHostRuntime());

    if (options.autoStart !== false && typeof window !== "undefined") {
      this.start();
    }
  }

  getState = (): StoreState => this.state;

  subscribe = (fn: Listener): (() => void) => {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  };

  private update(fn: (s: StoreState) => StoreState): void {
    const next = fn(this.state);
    if (next === this.state) return;
    this.state = next;
    for (const l of this.listeners) l();
  }

  start(): void {
    this.disposed = false;
    if (typeof document !== "undefined" && !this.visibilityHandler) {
      this.visibilityHandler = () => {
        if (document.hidden) {
          this.stopMeterLoop();
        } else if (this.state.mode === "host" && this.state.syncState === "ready") {
          this.startMeterLoop();
        }
      };
      document.addEventListener("visibilitychange", this.visibilityHandler);
    }
    void this.hydrate();
  }

  dispose(): void {
    this.disposed = true;
    this.stopMeterLoop();
    if (typeof document !== "undefined" && this.visibilityHandler) {
      document.removeEventListener("visibilitychange", this.visibilityHandler);
      this.visibilityHandler = null;
    }
  }

  /** Hydrates from the host `snapshot`. Falls back to Demo mode only when no `/api/call` exists. */
  async hydrate(): Promise<void> {
    this.update((s) => ({
      ...s,
      mode: "host",
      syncState: "hydrating",
      connectionError: null,
      localStatus: "Connecting to Superposition host…",
    }));

    try {
      const snap = await this.transport("snapshot", {});
      if (this.disposed) return;
      this.applySnapshot(snap, true);
      this.startMeterLoop();
    } catch (error) {
      if (this.disposed) return;
      if (this.allowDemoFallback && isMissingHttpEndpoint(error)) {
        const demo = createDemoSnapshot();
        this.lastRevision = demo.revision;
        this.update((s) => ({
          ...s,
          mode: "demo",
          syncState: "ready",
          connectionError: null,
          snapshot: demo,
          selectedRackId: demo.racks[0]?.id ?? "",
          selectedSlotIndex: 0,
          localStatus: null,
          localFault: null,
        }));
        return;
      }
      const message = errorText(error);
      this.update((s) => ({
        ...s,
        mode: "host",
        syncState: "error",
        connectionError: message,
        localStatus: `Host unavailable: ${message}`,
      }));
    }
  }

  private applySnapshot(snap: Snapshot, clearLocalStatus = false): void {
    this.lastRevision = snap.revision;
    this.update((s) => {
      const activePageId =
        s.activePageId && snap.pages.some((p) => p.id === s.activePageId)
          ? s.activePageId
          : null;
      const selectedRack =
        snap.racks.find((r) => r.id === s.selectedRackId) ?? snap.racks[0] ?? null;
      const selectedRackId = selectedRack?.id ?? "";
      const selectedSlotIndex = Math.max(
        0,
        Math.min(SP_LAYOUT.SLOT_COUNT - 1, s.selectedSlotIndex)
      );

      return {
        ...s,
        mode: "host",
        syncState: "ready",
        connectionError: null,
        snapshot: snap,
        activePageId,
        selectedRackId,
        selectedSlotIndex,
        localStatus: clearLocalStatus ? null : s.localStatus,
      };
    });
  }

  async refreshSnapshot(clearLocalStatus = false): Promise<Snapshot | null> {
    if (this.disposed || this.state.mode !== "host") return null;
    if (this.snapshotInFlight) {
      this.snapshotQueued = true;
      return null;
    }
    this.snapshotInFlight = true;
    try {
      const snap = await this.transport("snapshot", {});
      if (this.disposed) return null;
      this.applySnapshot(snap, clearLocalStatus);
      return snap;
    } catch (error) {
      if (!this.disposed) {
        const message = errorText(error);
        this.update((s) => ({ ...s, localFault: `Host sync failed: ${message}` }));
      }
      return null;
    } finally {
      this.snapshotInFlight = false;
      if (this.snapshotQueued && !this.disposed) {
        this.snapshotQueued = false;
        void this.refreshSnapshot();
      }
    }
  }

  /** One meter poll cycle; exposed for deterministic unit testing. */
  async pollMetersOnce(): Promise<void> {
    if (this.disposed || this.state.mode !== "host" || this.state.syncState !== "ready") return;
    if (this.metersInFlight) return;
    this.metersInFlight = true;
    try {
      const meters = await this.transport("meters", {});
      if (this.disposed) return;
      spMeterBus.pushHostMeters(meters);
      void syncStreamedWindows(meters.windowsVersion, async () =>
        (await this.transport("window.list", {})).windows,
      ).catch(() => undefined);
      if (meters.revision !== this.lastRevision) {
        await this.refreshSnapshot();
      }
    } catch {
      // Transient poll errors will retry on the next ~30 Hz tick.
    } finally {
      this.metersInFlight = false;
    }
  }

  private startMeterLoop(): void {
    if (this.disposed || this.pollRafId !== null) return;
    if (typeof window === "undefined") return;
    if (typeof document !== "undefined" && document.hidden) return;
    const step = (now: number) => {
      this.pollRafId = null;
      if (this.disposed || this.state.mode !== "host" || this.state.syncState !== "ready") return;
      if (typeof document !== "undefined" && document.hidden) return;
      if (now - this.lastMeterPollMs >= METER_POLL_INTERVAL_MS) {
        this.lastMeterPollMs = now;
        void this.pollMetersOnce();
      }
      this.pollRafId = requestAnimationFrame(step);
    };
    this.pollRafId = requestAnimationFrame(step);
  }

  private stopMeterLoop(): void {
    if (this.pollRafId !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(this.pollRafId);
    }
    this.pollRafId = null;
  }

  private ensureMutable(): string | null {
    if (this.state.syncState === "hydrating") {
      return "Waiting for host session to load…";
    }
    if (this.state.syncState === "error" || !this.state.snapshot) {
      return "Host session is unavailable";
    }
    return null;
  }

  private async runHostCall<M extends HostMethod>(
    method: M,
    params: HostParams<M>,
    options: { surfaceFault?: boolean; refresh?: boolean } = {}
  ): Promise<ActionResult<HostResult<M>>> {
    const blocked = this.ensureMutable();
    if (blocked) {
      return { ok: false, error: blocked };
    }
    if (this.state.mode === "demo") {
      return {
        ok: false,
        error: "Demo mode (no host connected) — start Superposition to modify a live session.",
      };
    }

    const surfaceFault = options.surfaceFault ?? true;
    const shouldRefresh = options.refresh ?? true;

    try {
      const result = await this.transport(method, params);
      if (surfaceFault) {
        this.update((s) => ({ ...s, localFault: null, localStatus: null }));
      }
      if (shouldRefresh) {
        await this.refreshSnapshot(true);
      }
      return { ok: true, result };
    } catch (error) {
      const message = errorText(error);
      if (surfaceFault) {
        this.update((s) => ({ ...s, localFault: message, localStatus: message }));
      }
      if (shouldRefresh) {
        await this.refreshSnapshot(false);
      }
      return { ok: false, error: message };
    }
  }

  // ---- Local View State ----

  setScreen(screen: SpScreen): void {
    this.update((s) => ({ ...s, screen }));
  }

  setSetupTab(setupTab: SetupTab): void {
    this.update((s) => ({ ...s, setupTab }));
  }

  setActivePage(pageId: string | null): void {
    this.update((s) => ({ ...s, activePageId: pageId }));
  }

  selectRack(rackId: string, openRackView = false): void {
    this.update((s) => ({
      ...s,
      selectedRackId: rackId,
      screen: openRackView ? "rack" : s.screen,
    }));
  }

  selectSlot(rackId: string, slotIndex: number, openRackView = false): void {
    this.update((s) => ({
      ...s,
      selectedRackId: rackId,
      selectedSlotIndex: Math.max(0, Math.min(SP_LAYOUT.SLOT_COUNT - 1, slotIndex)),
      screen: openRackView ? "rack" : s.screen,
    }));
  }

  visibleRacksFrom(s: StoreState): RackView[] {
    const racks = s.snapshot?.racks ?? [];
    if (!s.activePageId) return racks;
    const page = s.snapshot?.pages.find((p) => p.id === s.activePageId);
    if (!page) return racks;
    return racks.filter((r) => page.rackIds.includes(r.id));
  }

  stepRack(dir: -1 | 1): void {
    this.update((s) => {
      const visible = this.visibleRacksFrom(s);
      if (visible.length === 0) return s;
      const idx = visible.findIndex((r) => r.id === s.selectedRackId);
      const next = visible[Math.max(0, Math.min(visible.length - 1, (idx === -1 ? 0 : idx) + dir))];
      return next ? { ...s, selectedRackId: next.id } : s;
    });
  }

  setOverlay(overlay: SpOverlay): void {
    this.update((s) => ({ ...s, overlay }));
  }

  closeTopmost(): void {
    if (this.state.overlay.kind !== "none") {
      this.setOverlay({ kind: "none" });
      return;
    }
    if (this.state.localFault || this.state.snapshot?.fault) {
      void this.dismissFault();
      return;
    }
    if (this.state.screen === "setup") {
      this.setScreen("overview");
    }
  }

  // ---- Session & Fault ----

  async saveSession(): Promise<ActionResult<null>> {
    if (this.state.syncState === "hydrating") {
      const msg = "Waiting for host session to load before saving…";
      this.update((s) => ({ ...s, localStatus: msg }));
      return { ok: false, error: msg };
    }
    if (this.state.syncState === "error" || !this.state.snapshot) {
      const msg = "Cannot save: host session is unavailable";
      this.update((s) => ({ ...s, localStatus: msg, localFault: msg }));
      return { ok: false, error: msg };
    }
    if (this.state.mode === "demo") {
      const msg = "Demo mode (no host connected) — changes are not saved";
      this.update((s) => ({ ...s, localStatus: msg }));
      return { ok: false, error: msg };
    }
    if (this.state.saving) {
      return { ok: false, error: "Save already in progress" };
    }

    const sessionName = this.state.snapshot.session.name;
    this.update((s) => ({ ...s, saving: true, localStatus: `Saving ${sessionName}…` }));
    try {
      await this.transport("session.save", {});
      this.update((s) => ({ ...s, saving: false, localFault: null, localStatus: null }));
      await this.refreshSnapshot(true);
      return { ok: true, result: null };
    } catch (error) {
      const message = errorText(error);
      this.update((s) => ({
        ...s,
        saving: false,
        localFault: message,
        localStatus: `Save failed: ${message}`,
      }));
      await this.refreshSnapshot(false);
      return { ok: false, error: message };
    }
  }

  async restoreRecovery(): Promise<ActionResult<null>> {
    return this.runHostCall("session.restoreRecovery", {});
  }

  async discardRecovery(): Promise<ActionResult<null>> {
    return this.runHostCall("session.discardRecovery", {});
  }

  async dismissFault(): Promise<void> {
    this.update((s) => ({ ...s, localFault: null }));
    if (this.state.mode === "host" && this.state.syncState === "ready" && this.state.snapshot?.fault) {
      await this.runHostCall("fault.dismiss", {}, { surfaceFault: false });
    }
  }

  // ---- Engine ----

  async toggleEngine(): Promise<ActionResult<null>> {
    const blocked = this.ensureMutable();
    if (blocked) return { ok: false, error: blocked };
    if (this.state.mode === "demo") {
      const msg = "Demo mode (no host connected) — audio engine is unavailable";
      this.update((s) => ({ ...s, localStatus: msg }));
      return { ok: false, error: msg };
    }
    if (this.state.engineBusy) return { ok: false, error: "Engine transition in progress" };

    const isOnline = this.state.snapshot?.engine.state === "online";
    this.update((s) => ({
      ...s,
      engineBusy: true,
      localStatus: isOnline ? "Stopping audio engine…" : "Starting audio engine…",
    }));
    const res = await this.runHostCall(isOnline ? "engine.stop" : "engine.start", {});
    this.update((s) => ({ ...s, engineBusy: false }));
    return res;
  }

  // ---- Racks ----

  async addRack(): Promise<ActionResult<{ rackId: string }>> {
    const pageId = this.state.activePageId ?? undefined;
    const res = await this.runHostCall("rack.add", pageId ? { pageId } : {});
    if (res.ok && res.result) {
      this.update((s) => ({ ...s, selectedRackId: res.result!.rackId, selectedSlotIndex: 0 }));
    }
    return res;
  }

  async removeRack(rackId: string): Promise<ActionResult<null>> {
    return this.runHostCall("rack.remove", { rackId });
  }

  async moveRack(rackId: string, toIndex: number): Promise<ActionResult<null>> {
    return this.runHostCall("rack.move", { rackId, toIndex });
  }

  async renameRack(rackId: string, name: string): Promise<ActionResult<null>> {
    return this.runHostCall("rack.rename", { rackId, name });
  }

  setRackGainLive(rackId: string, gainDb: number): void {
    if (this.state.mode !== "host" || this.state.syncState !== "ready") return;
    if (this.state.snapshot?.engine.state !== "online") return;
    const now = performance.now();
    const last = this.gainThrottleAt.get(rackId) ?? 0;
    if (now - last < GAIN_DRAG_THROTTLE_MS) return;
    this.gainThrottleAt.set(rackId, now);
    void this.transport("rack.setControls", {
      rackId,
      gainDb: normalizeGainForHost(gainDb),
    }).catch(() => {
      // Final release commit surfaces any host refusal.
    });
  }

  async setRackGain(rackId: string, gainDb: number): Promise<ActionResult<null>> {
    this.gainThrottleAt.delete(rackId);
    return this.runHostCall("rack.setControls", {
      rackId,
      gainDb: normalizeGainForHost(gainDb),
    });
  }

  async toggleRackMute(rackId: string): Promise<ActionResult<null>> {
    const rack = this.state.snapshot?.racks.find((r) => r.id === rackId);
    if (!rack) return { ok: false, error: "Rack not found" };
    return this.runHostCall("rack.setControls", { rackId, muted: !rack.muted });
  }

  async toggleRackBypass(rackId: string): Promise<ActionResult<null>> {
    const rack = this.state.snapshot?.racks.find((r) => r.id === rackId);
    if (!rack) return { ok: false, error: "Rack not found" };
    return this.runHostCall("rack.setControls", { rackId, bypassed: !rack.bypassed });
  }

  async setRackRoute(rackId: string, route: RackChannelRoute): Promise<ActionResult<null>> {
    return this.runHostCall(
      "rack.setRoute",
      { rackId, input: route.input, output: route.output },
      { surfaceFault: false }
    );
  }

  async loadRack(rackId: string): Promise<ActionResult<null>> {
    return this.runHostCall("rack.load", { rackId });
  }

  async retryRackRestart(rackId: string): Promise<ActionResult<null>> {
    return this.runHostCall("rack.retryRestart", { rackId });
  }

  // ---- Slots & Editors ----

  async addPluginToRack(rackId: string, buildId: string): Promise<ActionResult<{ slotId: string }>> {
    const res = await this.runHostCall("slot.add", { rackId, buildId }, { surfaceFault: false });
    if (res.ok && res.result) {
      const rack = this.state.snapshot?.racks.find((r) => r.id === rackId);
      const newIndex = rack ? Math.max(0, rack.slots.findIndex((sl) => sl.id === res.result!.slotId)) : 0;
      this.update((s) => ({
        ...s,
        overlay: { kind: "none" },
        selectedRackId: rackId,
        selectedSlotIndex: newIndex,
      }));
    }
    return res;
  }

  async removeSlot(rackId: string, slotId: string): Promise<ActionResult<null>> {
    return this.runHostCall("slot.remove", { rackId, slotId });
  }

  async swapSlots(rackId: string, from: number, to: number): Promise<ActionResult<null>> {
    const res = await this.runHostCall("slot.swap", { rackId, from, to });
    if (res.ok && this.state.selectedRackId === rackId && this.state.selectedSlotIndex === from) {
      this.update((s) => ({ ...s, selectedSlotIndex: to }));
    }
    return res;
  }

  async toggleSlotBypass(rackId: string, slotId: string): Promise<ActionResult<null>> {
    const slot = this.state.snapshot?.racks
      .find((r) => r.id === rackId)
      ?.slots.find((sl) => sl.id === slotId);
    if (!slot) return { ok: false, error: "Slot not found" };
    return this.runHostCall("slot.setBypass", { rackId, slotId, bypassed: !slot.bypassed });
  }

  async setSlotSidechain(
    rackId: string,
    slotId: string,
    source: SidechainSource | null
  ): Promise<ActionResult<null>> {
    return this.runHostCall(
      "slot.setSidechain",
      { rackId, slotId, source },
      { surfaceFault: false }
    );
  }

  async togglePinSlot(rackId: string, slotId: string): Promise<ActionResult<null>> {
    const pinned = Boolean(
      this.state.snapshot?.hotPlugins.some((p) => p.rackId === rackId && p.slotId === slotId)
    );
    return this.runHostCall("slot.setPinned", { rackId, slotId, pinned: !pinned });
  }

  async openEditor(rackId: string, slotId: string): Promise<ActionResult<null>> {
    return this.runHostCall("editor.open", { rackId, slotId });
  }

  async closeEditor(rackId: string, slotId: string): Promise<ActionResult<null>> {
    return this.runHostCall("editor.close", { rackId, slotId });
  }

  async toggleSelectedSlotEditor(): Promise<ActionResult<null>> {
    const rack = this.state.snapshot?.racks.find((r) => r.id === this.state.selectedRackId);
    const slot = rack?.slots[this.state.selectedSlotIndex];
    if (!rack || !slot) return { ok: false, error: "No plug-in slot selected" };
    return slot.editorOpen ? this.closeEditor(rack.id, slot.id) : this.openEditor(rack.id, slot.id);
  }

  // ---- Pages ----

  async addPage(name?: string, rackIds?: string[]): Promise<ActionResult<{ pageId: string }>> {
    const params: { name?: string; rackIds?: string[] } = {};
    if (name !== undefined && name.trim().length > 0) params.name = name.trim();
    if (rackIds !== undefined) params.rackIds = rackIds;
    const res = await this.runHostCall("page.add", params);
    if (res.ok && res.result) {
      this.update((s) => ({ ...s, activePageId: res.result!.pageId }));
    }
    return res;
  }

  async removePage(pageId: string): Promise<ActionResult<null>> {
    return this.runHostCall("page.remove", { pageId });
  }

  async renamePage(pageId: string, name: string): Promise<ActionResult<null>> {
    return this.runHostCall("page.rename", { pageId, name }, { surfaceFault: false });
  }

  async setPageRack(pageId: string, rackId: string, included: boolean): Promise<ActionResult<null>> {
    return this.runHostCall("page.setRack", { pageId, rackId, included }, { surfaceFault: false });
  }

  // ---- Scenes ----

  async getSceneParameters(sceneId?: string): Promise<ActionResult<ParameterChoice[]>> {
    const blocked = this.ensureMutable();
    if (blocked) return { ok: false, error: blocked };
    if (this.state.mode === "demo") return { ok: true, result: [] };
    try {
      const result = await this.transport("scene.parameters", sceneId ? { sceneId } : {});
      return { ok: true, result };
    } catch (error) {
      return { ok: false, error: errorText(error) };
    }
  }

  async captureScene(scope: SceneScope = {}): Promise<ActionResult<{ sceneId: string }>> {
    return this.runHostCall("scene.capture", scope);
  }

  async editScene(sceneId: string, scope: SceneScope): Promise<ActionResult<null>> {
    return this.runHostCall("scene.edit", { sceneId, ...scope }, { surfaceFault: false });
  }

  async updateActiveScene(): Promise<ActionResult<null>> {
    const sceneId = this.state.snapshot?.activeSceneId;
    if (!sceneId) return { ok: false, error: "No active scene to update" };
    return this.runHostCall("scene.update", { sceneId });
  }

  async recallScene(sceneId: string): Promise<ActionResult<null>> {
    return this.runHostCall("scene.recall", { sceneId });
  }

  async setFadeMs(fadeMs: number): Promise<ActionResult<null>> {
    const clamped = Math.max(0, Math.min(10000, Math.round(fadeMs)));
    return this.runHostCall("scene.setFade", { fadeMs: clamped });
  }

  async stepFadeMs(delta: number): Promise<ActionResult<null>> {
    const current = this.state.snapshot?.fadeMs ?? 250;
    return this.setFadeMs(current + delta);
  }

  // ---- Audio, MIDI, Plug-ins, Tunnel ----

  async refreshAudioDevices(): Promise<ActionResult<null>> {
    return this.runHostCall("audio.refreshDevices", {});
  }

  async setAudioDevices(outputId: string, inputId: string | null): Promise<ActionResult<null>> {
    return this.runHostCall("audio.setDevices", { outputId, inputId });
  }

  async setBufferFrames(frames: number): Promise<ActionResult<null>> {
    return this.runHostCall("audio.setBufferFrames", { frames });
  }

  async setSampleRate(sampleRateHz: number): Promise<ActionResult<null>> {
    return this.runHostCall("audio.setSampleRate", { sampleRateHz });
  }

  async refreshMidiPorts(): Promise<ActionResult<null>> {
    return this.runHostCall("midi.refreshPorts", {});
  }

  async setMidiPort(portId: string | null): Promise<ActionResult<null>> {
    return this.runHostCall("midi.setPort", { portId });
  }

  async armMidiLearn(): Promise<ActionResult<null>> {
    return this.runHostCall("midi.armLearn", {});
  }

  async cancelMidiLearn(): Promise<ActionResult<null>> {
    return this.runHostCall("midi.cancelLearn", {});
  }

  async removeMidiMapping(mappingId: string): Promise<ActionResult<null>> {
    return this.runHostCall("midi.removeMapping", { mappingId });
  }

  async rescanPlugins(): Promise<ActionResult<{ bundles: number }>> {
    const blocked = this.ensureMutable();
    if (blocked) return { ok: false, error: blocked };
    if (this.state.mode === "demo") {
      const msg = "Demo mode (no host connected) — plug-in scan is unavailable";
      this.update((s) => ({ ...s, localStatus: msg }));
      return { ok: false, error: msg };
    }
    this.update((s) => ({ ...s, scanning: true, localStatus: "Scanning VST3 plug-in bundles…" }));
    const res = await this.runHostCall("plugin.scan", {});
    this.update((s) => ({ ...s, scanning: false }));
    return res;
  }

  async retryQuarantinedPlugin(fingerprint: string): Promise<ActionResult<null>> {
    return this.runHostCall("plugin.retryQuarantined", { fingerprint });
  }

  async runWindowsProgram(path: string): Promise<ActionResult<null>> {
    return this.runHostCall("windows.runProgram", { path });
  }

  async startTunnel(settings: TunnelSettings): Promise<ActionResult<null>> {
    return this.runHostCall("tunnel.start", settings);
  }

  async stopTunnel(): Promise<ActionResult<null>> {
    return this.runHostCall("tunnel.stop", {});
  }
}

const isTestEnv = typeof process !== "undefined" && Boolean(process.env.VITEST);

export const spStore = new SuperpositionStore({
  autoStart: !isTestEnv,
});

const StoreContext = React.createContext<SuperpositionStore>(spStore);

export function StoreProvider({
  store,
  children,
}: {
  store: SuperpositionStore;
  children: React.ReactNode;
}) {
  return React.createElement(StoreContext.Provider, { value: store }, children);
}

export function useSpStore(): SuperpositionStore {
  return React.useContext(StoreContext);
}

export function useSpState<T>(selector: (s: StoreState) => T): T {
  const store = useSpStore();
  return useSyncExternalStore(
    store.subscribe,
    () => selector(store.getState()),
    () => selector(store.getState())
  );
}
