import { useSyncExternalStore } from "react";
import { createDemoSession } from "@/engine/demoSession";
import { spMeterBus } from "@/engine/meterBus";
import type { CatalogPlugin, SessionState, SetupTab, SpScreen } from "@/engine/types";
import { SP_LAYOUT } from "@/lib/tokens";

type Listener = () => void;

class SuperpositionStore {
  private state: SessionState = createDemoSession();
  private listeners = new Set<Listener>();
  private liveGains = new Map<string, number>();

  constructor() {
    if (typeof window !== "undefined") {
      spMeterBus.startDemo(
        () => this.state.racks.map((r) => r.id),
        (id) => {
          const r = this.state.racks.find((x) => x.id === id);
          return {
            muted: r?.muted ?? false,
            gainDb: this.liveGains.get(id) ?? r?.gainDb ?? -60,
            online: this.state.engineOnline,
          };
        }
      );
      this.hydrateFromHost();
    }
  }

  getState = (): SessionState => this.state;

  subscribe = (fn: Listener): (() => void) => {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  };

  private update(fn: (s: SessionState) => SessionState): void {
    this.state = fn(this.state);
    for (const l of this.listeners) l();
  }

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

  stepRack(dir: -1 | 1): void {
    this.update((s) => {
      const visible = this.visibleRacksFrom(s);
      const idx = visible.findIndex((r) => r.id === s.selectedRackId);
      const next = visible[Math.max(0, Math.min(visible.length - 1, (idx === -1 ? 0 : idx) + dir))];
      return next ? { ...s, selectedRackId: next.id } : s;
    });
  }

  visibleRacksFrom(s: SessionState) {
    if (!s.activePageId) return s.racks;
    const page = s.pages.find((p) => p.id === s.activePageId);
    if (!page) return s.racks;
    return s.racks.filter((r) => page.rackIds.includes(r.id));
  }

  openSlot(rackId: string, slotIndex: number): void {
    this.update((s) => ({
      ...s,
      selectedRackId: rackId,
      selectedSlotIndex: slotIndex,
      screen: "rack",
      racks: s.racks.map((r) => ({
        ...r,
        slots: r.slots.map((sl, i) => {
          if (!sl) return null;
          const healthyState =
            sl.state === "ready" || sl.state === "bypassed" || sl.state === "editor-open";
          const isTarget = r.id === rackId && i === slotIndex;
          return {
            ...sl,
            editorOpen: isTarget ? true : sl.editorPoppedOut ? sl.editorOpen : false,
            state: !healthyState
              ? sl.state
              : isTarget
                ? ("editor-open" as const)
                : sl.bypassed
                  ? ("bypassed" as const)
                  : ("ready" as const),
          };
        }),
      })),
    }));
  }

  toggleSlotEditor(rackId: string, slotIndex: number): void {
    this.update((s) => ({
      ...s,
      racks: s.racks.map((r) =>
        r.id !== rackId
          ? r
          : {
              ...r,
              slots: r.slots.map((sl, i) => {
                if (!sl || i !== slotIndex) return sl;
                const nextOpen = !sl.editorOpen;
                const healthyState =
                  sl.state === "ready" || sl.state === "bypassed" || sl.state === "editor-open";
                return {
                  ...sl,
                  editorOpen: nextOpen,
                  state: !healthyState
                    ? sl.state
                    : nextOpen
                      ? "editor-open"
                      : sl.bypassed
                        ? "bypassed"
                        : "ready",
                };
              }),
            }
      ),
    }));
  }

  toggleSlotPopOut(rackId: string, slotIndex: number): void {
    this.update((s) => ({
      ...s,
      racks: s.racks.map((r) =>
        r.id !== rackId
          ? r
          : {
              ...r,
              slots: r.slots.map((sl, i) =>
                sl && i === slotIndex ? { ...sl, editorPoppedOut: !sl.editorPoppedOut } : sl
              ),
            }
      ),
    }));
  }

  /** Zero-React-commit live rack gain drag preview. */
  setRackGainLive(rackId: string, gainDb: number): void {
    const clamped = !Number.isFinite(gainDb) || gainDb <= -60 ? -Infinity : Math.max(-60, Math.min(12, gainDb));
    this.liveGains.set(rackId, clamped);
  }

  setRackGain(rackId: string, gainDb: number): void {
    const clamped = !Number.isFinite(gainDb) || gainDb <= -60 ? -Infinity : Math.max(-60, Math.min(12, gainDb));
    this.liveGains.delete(rackId);
    this.update((s) => {
      const target = s.racks.find((r) => r.id === rackId);
      if (!target || Object.is(target.gainDb, clamped)) return s;
      return {
        ...s,
        dirty: true,
        racks: s.racks.map((r) => (r.id === rackId ? { ...r, gainDb: clamped } : r)),
      };
    });
  }

  toggleRackMute(rackId: string): void {
    this.update((s) => ({
      ...s,
      dirty: true,
      racks: s.racks.map((r) => (r.id === rackId ? { ...r, muted: !r.muted } : r)),
    }));
  }

  toggleRackBypass(rackId: string): void {
    this.update((s) => ({
      ...s,
      dirty: true,
      racks: s.racks.map((r) => (r.id === rackId ? { ...r, bypassed: !r.bypassed } : r)),
    }));
  }

  toggleSlotBypass(rackId: string, slotIndex: number): void {
    this.update((s) => ({
      ...s,
      dirty: true,
      racks: s.racks.map((r) =>
        r.id !== rackId
          ? r
          : {
              ...r,
              slots: r.slots.map((sl, i) =>
                sl && i === slotIndex
                  ? {
                      ...sl,
                      bypassed: !sl.bypassed,
                      state:
                        sl.state === "ready" || sl.state === "bypassed" || sl.state === "editor-open"
                          ? sl.editorOpen
                            ? "editor-open"
                            : !sl.bypassed
                              ? "bypassed"
                              : "ready"
                          : sl.state,
                    }
                  : sl
              ),
            }
      ),
    }));
  }

  addPluginToSlot(rackId: string, slotIndex: number, plugin: CatalogPlugin): void {
    this.update((s) => ({
      ...s,
      dirty: true,
      overlay: { kind: "none" },
      selectedRackId: rackId,
      selectedSlotIndex: slotIndex,
      racks: s.racks.map((r) =>
        r.id !== rackId
          ? r
          : {
              ...r,
              slots: r.slots.map((sl, i) =>
                i === slotIndex
                  ? {
                      id: `slot-${Date.now()}`,
                      name: plugin.name,
                      vendor: plugin.vendor,
                      platform: plugin.platform,
                      state: "ready",
                      bypassed: false,
                      sidechain: null,
                      previewAge: "Just now",
                      accentHue: plugin.accentHue,
                      editorOpen: false,
                      editorPoppedOut: false,
                      latencySamples: plugin.platform === "windows" ? 64 : 0,
                    }
                  : sl
              ),
            }
      ),
    }));
  }

  togglePinSlot(rackId: string, slotIndex: number): void {
    this.update((s) => {
      const exists = s.hotPlugins.some((p) => p.rackId === rackId && p.slotIndex === slotIndex);
      if (exists) {
        return {
          ...s,
          dirty: true,
          hotPlugins: s.hotPlugins.filter((p) => !(p.rackId === rackId && p.slotIndex === slotIndex)),
        };
      }
      if (s.hotPlugins.length >= SP_LAYOUT.MAX_HOT_PLUGINS) {
        return { ...s, statusMessage: "Hot plug-ins holds at most 12 pins." };
      }
      return {
        ...s,
        dirty: true,
        hotPlugins: [...s.hotPlugins, { rackId, slotIndex }],
      };
    });
  }

  addRack(): void {
    this.update((s) => {
      if (s.racks.length >= SP_LAYOUT.MAX_RACKS) return s;
      const idx = s.racks.length + 1;
      const id = `rack-${Date.now()}`;
      return {
        ...s,
        dirty: true,
        selectedRackId: id,
        racks: [
          ...s.racks,
          {
            id,
            index: idx,
            name: `Rack ${String(idx).padStart(2, "0")}`,
            inputLabel: `In ${idx}`,
            outputLabel: `Out ${idx}`,
            routeWarning: false,
            gainDb: 0,
            muted: false,
            bypassed: false,
            pipelined: false,
            slots: [null, null, null, null, null, null, null, null],
          },
        ],
      };
    });
  }

  toggleEngine(): void {
    this.update((s) => ({
      ...s,
      engineOnline: !s.engineOnline,
      statusMessage: !s.engineOnline ? "Audio engine started" : "Audio engine stopped",
    }));
  }

  private invokeTauri<T>(command: string, args?: Record<string, unknown>): Promise<T> | null {
    if (typeof window === "undefined") return null;
    const internals = (
      window as Window & {
        __TAURI_INTERNALS__?: {
          invoke?: <R>(cmd: string, payload?: Record<string, unknown>) => Promise<R>;
        };
      }
    ).__TAURI_INTERNALS__;
    if (typeof internals?.invoke !== "function") return null;
    return internals.invoke<T>(command, args);
  }

  private mapHostCatalog(
    items: Array<{ id: string; name: string; vendor: string; platform: string }>
  ): CatalogPlugin[] {
    return items.map((item) => ({
      id: item.id,
      name: item.name,
      vendor: item.vendor,
      platform: item.platform === "Windows (Wine)" ? "windows" : "native",
      category: "VST3",
      accentHue: "#3B82F6",
    }));
  }

  private hydrateFromHost(): void {
    const ipc = this.invokeTauri<{
      dirty: boolean;
      racks: Array<{ id: string; name: string; gain_db: number; muted: boolean; bypassed: boolean }>;
      catalog: Array<{ id: string; name: string; vendor: string; platform: string }>;
    }>("session_summary");
    if (!ipc) return;
    void ipc
      .then((summary) => {
        this.update((s) => {
          const catalog = this.mapHostCatalog(summary.catalog);
          const racks =
            summary.racks.length > 0
              ? summary.racks.map((hr, idx) => ({
                  id: hr.id,
                  index: idx + 1,
                  name: hr.name,
                  inputLabel: "In 1-2",
                  outputLabel: "Out 1-2",
                  routeWarning: false,
                  gainDb: hr.gain_db <= -60 ? -Infinity : hr.gain_db,
                  muted: hr.muted,
                  bypassed: hr.bypassed,
                  pipelined: false,
                  slots: [null, null, null, null, null, null, null, null] as SessionState["racks"][number]["slots"],
                }))
              : s.racks;
          return {
            ...s,
            dirty: summary.dirty,
            catalog,
            racks,
            selectedRackId: racks[0]?.id ?? s.selectedRackId,
          };
        });
      })
      .catch(() => {
        // Keep demo session if host summary fails
      });
  }

  saveSession(): void {
    const racksPayload = this.state.racks.map((r) => ({
      id: r.id,
      name: r.name,
      gain_db: Number.isFinite(r.gainDb) ? r.gainDb : -120,
      muted: r.muted,
      bypassed: r.bypassed,
    }));
    const ipc = this.invokeTauri<void>("save_session", { racks: racksPayload });
    if (ipc) {
      this.update((s) => ({ ...s, statusMessage: `Saving ${s.sessionName}…` }));
      void ipc
        .then(() => {
          this.update((s) => ({
            ...s,
            dirty: false,
            statusMessage: `Saved ${s.sessionName}`,
          }));
        })
        .catch((err: unknown) => {
          this.update((s) => ({
            ...s,
            statusMessage: `Save failed: ${String(err)}`,
          }));
        });
      return;
    }
    this.update((s) => ({
      ...s,
      dirty: false,
      statusMessage: `Saved ${s.sessionName}`,
    }));
  }

  rescanPlugins(): void {
    const ipc = this.invokeTauri<
      Array<{ id: string; name: string; vendor: string; platform: string; sidechain_capable?: boolean }>
    >("scan_plugins");
    if (ipc) {
      this.update((s) => ({ ...s, statusMessage: "Scanning VST3 plug-in bundles…" }));
      void ipc
        .then((items) => {
          const catalog = this.mapHostCatalog(items);
          this.update((s) => ({
            ...s,
            catalog,
            statusMessage: `Scanned plug-ins (${catalog.length} in catalog)`,
          }));
        })
        .catch((err: unknown) => {
          this.update((s) => ({
            ...s,
            statusMessage: `Plug-in scan failed: ${String(err)}`,
          }));
        });
      return;
    }
    this.update((s) => ({
      ...s,
      statusMessage: `Plug-in catalog up to date (${s.catalog.length} bundles)`,
    }));
  }

  private captureRackSnapshots(racks: SessionState["racks"]) {
    const snap: Record<string, { gainDb: number; muted: boolean; bypassed: boolean; slotBypasses: boolean[] }> = {};
    for (const r of racks) {
      snap[r.id] = {
        gainDb: r.gainDb,
        muted: r.muted,
        bypassed: r.bypassed,
        slotBypasses: r.slots.map((sl) => sl?.bypassed ?? false),
      };
    }
    return snap;
  }

  recallScene(sceneId: string): void {
    this.liveGains.clear();
    this.update((s) => {
      const scene = s.scenes.find((x) => x.id === sceneId);
      if (!scene) return s;
      const racks = s.racks.map((r) => {
        const snap = scene.racks[r.id];
        if (!snap) return r;
        return {
          ...r,
          gainDb: snap.gainDb,
          muted: snap.muted,
          bypassed: snap.bypassed,
          slots: r.slots.map((sl, i) => {
            if (!sl) return null;
            // Preserve engine health states (missing, failed, loading, recovering, not-loaded)
            const healthyState =
              sl.state === "ready" || sl.state === "bypassed" || sl.state === "editor-open";
            if (!healthyState) {
              return sl;
            }
            const bypassed = snap.slotBypasses[i] ?? sl.bypassed;
            return {
              ...sl,
              bypassed,
              state: sl.editorOpen
                ? ("editor-open" as const)
                : bypassed
                  ? ("bypassed" as const)
                  : ("ready" as const),
            };
          }),
        };
      });
      return {
        ...s,
        activeSceneId: sceneId,
        racks,
        statusMessage: `Recalled ${scene.name} (${s.fadeMs} ms)`,
      };
    });
  }

  stepFadeMs(delta: number): void {
    this.update((s) => ({
      ...s,
      fadeMs: Math.max(0, Math.min(10000, s.fadeMs + delta)),
    }));
  }

  updateActiveScene(): void {
    this.update((s) => {
      const snapshot = this.captureRackSnapshots(s.racks);
      const active = s.scenes.find((x) => x.id === s.activeSceneId);
      return {
        ...s,
        dirty: true,
        scenes: s.scenes.map((sc) => (sc.id === s.activeSceneId ? { ...sc, racks: snapshot } : sc)),
        statusMessage: `Updated ${active?.name ?? "scene"} with current rack parameters`,
      };
    });
  }

  captureScene(): void {
    this.update((s) => {
      const idx = s.scenes.length + 1;
      const id = `sc-${Date.now()}`;
      const snapshot = this.captureRackSnapshots(s.racks);
      return {
        ...s,
        dirty: true,
        activeSceneId: id,
        scenes: [...s.scenes, { id, index: idx, name: `Scene ${idx}`, racks: snapshot }],
        statusMessage: `Captured Scene ${idx}`,
      };
    });
  }

  setOverlay(overlay: SessionState["overlay"]): void {
    this.update((s) => ({ ...s, overlay }));
  }

  dismissFault(): void {
    this.update((s) => ({ ...s, faultBanner: null }));
  }

  closeTopmost(): void {
    if (this.state.overlay.kind !== "none") {
      this.setOverlay({ kind: "none" });
      return;
    }
    if (this.state.faultBanner) {
      this.dismissFault();
      return;
    }
    if (this.state.screen === "setup") {
      this.setScreen("overview");
    }
  }
}

export const spStore = new SuperpositionStore();

export function useSpState<T>(selector: (s: SessionState) => T): T {
  return useSyncExternalStore(
    spStore.subscribe,
    () => selector(spStore.getState()),
    () => selector(spStore.getState())
  );
}
