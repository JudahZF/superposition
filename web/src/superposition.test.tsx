import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "@/App";
import {
  HostError,
  type HostMethod,
  type HostParams,
  type HostResult,
  type Meters,
  type ParameterChoice,
  type Snapshot,
} from "@/engine/hostApi";
import { spMeterBus } from "@/engine/meterBus";
import { StoreProvider, SuperpositionStore, type HostCallTransport } from "@/engine/store";
import {
  contrastRatio,
  faderDbToPos,
  faderPosToDb,
  overviewVisibleStripCapacity,
  SP_LAYOUT,
  TOKENS,
} from "@/lib/tokens";

function makeSnapshot(overrides: Partial<Snapshot> = {}): Snapshot {
  return {
    revision: 1,
    session: {
      name: "Stage Test",
      dirty: true,
      savedAtMs: null,
      recovery: null,
    },
    status: "Session loaded",
    fault: null,
    engine: {
      state: "offline",
      outputDevice: "Studio Interface",
      inputDevice: "Studio Interface",
      sampleRateHz: 48000,
      bufferFrames: 128,
      bufferLatencyMs: (128 * 1000) / 48000,
      cpuLoad: null,
      deadlineMisses: null,
      restarts: 0,
    },
    audio: {
      outputs: [{ id: "dev-1", name: "Studio Interface", channels: 16 }],
      inputs: [{ id: "dev-1", name: "Studio Interface", channels: 16 }],
      selectedOutputId: "dev-1",
      selectedInputId: "dev-1",
      bufferChoices: [64, 128, 256],
      sampleRateChoices: [48000, 96000],
      savedOutputMissing: null,
    },
    midi: {
      ports: [{ id: "midi-1", name: "X-Touch" }],
      selectedPortId: "midi-1",
      learnArmed: false,
      learnTarget: null,
      mappings: [],
    },
    racks: [
      {
        id: "rack-1",
        name: "Lead Vox",
        route: {
          input: { kind: "mono", channel: 0 },
          output: { kind: "stereo", left: 0, right: 1 },
        },
        inputLabel: "In 1",
        outputLabel: "Out 1-2",
        routeFits: true,
        gainDb: 0,
        muted: false,
        bypassed: false,
        state: "not-loaded",
        latencySamples: 64,
        pipelined: false,
        overDryLimit: false,
        restarts: 0,
        restartFailed: false,
        hostUpdateRequested: false,
        deadlineMisses: null,
        protocolRejections: null,
        slots: [
          {
            id: "slot-1",
            buildId: "comp@sha256:abc",
            classId: "comp",
            name: "Pro-C 2",
            vendor: "FabFilter",
            platform: "native",
            bypassed: false,
            sidechain: { kind: "input", left: 2, right: 3 },
            sidechainLabel: "SC in 3-4",
            sidechainCapable: true,
            state: "ready",
            editorOpen: false,
            previewCapturedAtMs: null,
          },
        ],
      },
      {
        id: "rack-2",
        name: "Kick",
        route: {
          input: { kind: "mono", channel: 4 },
          output: { kind: "stereo", left: 2, right: 3 },
        },
        inputLabel: "In 5",
        outputLabel: "Out 3-4",
        routeFits: true,
        gainDb: -2,
        muted: false,
        bypassed: false,
        state: "not-loaded",
        latencySamples: null,
        pipelined: false,
        overDryLimit: false,
        restarts: 0,
        restartFailed: false,
        hostUpdateRequested: false,
        deadlineMisses: null,
        protocolRejections: null,
        slots: [],
      },
    ],
    pages: [{ id: "page-1", name: "Vocals", rackIds: ["rack-1"] }],
    scenes: [
      {
        id: "scene-1",
        name: "Verse",
        transitionMs: 250,
        rackIds: ["rack-1", "rack-2"],
        parameterCount: 1,
      },
    ],
    activeSceneId: "scene-1",
    fadeMs: 250,
    hotPlugins: [],
    plugins: {
      catalog: [],
      unavailable: [],
      quarantined: [],
      staleEntries: 0,
      lastScanAtMs: null,
      windowsAvailable: false,
    },
    diagnostics: [],
    tunnel: null,
    ...overrides,
  };
}

afterEach(() => {
  cleanup();
  spMeterBus.reset();
});

describe("Superposition design token & WCAG AA parity", () => {
  it("matches all approved Quanta tokens", () => {
    expect(TOKENS.base).toBe("#0A0A0A");
    expect(TOKENS.surface).toBe("#111111");
    expect(TOKENS.text).toBe("#F5F5F5");
    expect(TOKENS.accent).toBe("#346BF1");
    expect(TOKENS.warn).toBe("#FE9A00");
    expect(TOKENS.fault).toBe("#FB414A");
    expect(TOKENS.info).toBe("#3B82F6");
  });

  it("passes WCAG AA contrast ratios on active pairings", () => {
    expect(contrastRatio(TOKENS.text, TOKENS.base)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(TOKENS.text, TOKENS.surface)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(TOKENS.text, TOKENS.hoverFill)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(TOKENS.accentText, TOKENS.accent)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(TOKENS.warn, TOKENS.warnTint)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(TOKENS.fault, TOKENS.faultTint)).toBeGreaterThanOrEqual(4.5);
  });

  it("fits 13 rack strips across 1920 px and keeps fader taper exact across unity", () => {
    expect(SP_LAYOUT.OVERVIEW_STRIP).toBe(124);
    expect(overviewVisibleStripCapacity(1920)).toBeGreaterThanOrEqual(13);
    expect(faderDbToPos(0)).toBeCloseTo(0.75);
    expect(faderPosToDb(0.75)).toBeCloseTo(0);
    expect(faderPosToDb(0)).toBe(-Infinity);
  });
});

describe("Host-backed store and overlays", () => {
  it("blocks mutations until initial snapshot arrives and uses host-assigned route labels", async () => {
    let resolveInitial!: (snap: Snapshot) => void;
    const calls: Array<{ method: string; params: unknown }> = [];
    let current = makeSnapshot({
      racks: [
        {
          ...makeSnapshot().racks[0],
          inputLabel: "In 9",
          outputLabel: "Out 11-12",
        },
      ],
    });

    const transport: HostCallTransport = async <M extends HostMethod>(
      method: M,
      params?: HostParams<M>
    ): Promise<HostResult<M>> => {
      calls.push({ method, params });
      if (method === "snapshot" && calls.length === 1) {
        return (await new Promise<Snapshot>((resolve) => {
          resolveInitial = resolve;
        })) as HostResult<M>;
      }
      if (method === "snapshot") {
        return current as HostResult<M>;
      }
      if (method === "rack.add") {
        current = {
          ...current,
          revision: current.revision + 1,
          racks: [
            ...current.racks,
            {
              ...makeSnapshot().racks[1],
              id: "rack-host-assigned",
              name: "Rack 2",
              inputLabel: "In 13",
              outputLabel: "Out 15-16",
            },
          ],
        };
        return { rackId: "rack-host-assigned" } as HostResult<M>;
      }
      return null as HostResult<M>;
    };

    const store = new SuperpositionStore({ transport, autoStart: false, allowDemoFallback: false });
    const hydratePromise = store.hydrate();

    // While hydrating, mutations must be blocked and not sent to host.
    const blockedAdd = await store.addRack();
    const blockedSave = await store.saveSession();
    expect(blockedAdd.ok).toBe(false);
    expect(blockedSave.ok).toBe(false);
    expect(calls.map((c) => c.method)).toEqual(["snapshot"]);

    resolveInitial(current);
    await hydratePromise;

    expect(store.getState().syncState).toBe("ready");
    const added = await store.addRack();
    expect(added.ok).toBe(true);
    const addedRack = store.getState().snapshot?.racks.find((r) => r.id === "rack-host-assigned");
    expect(addedRack?.inputLabel).toBe("In 13");
    expect(addedRack?.outputLabel).toBe("Out 15-16");
    store.dispose();
  });

  it("reports save success only after session.save resolves, shows errors, and trusts host dirty state", async () => {
    let snap = makeSnapshot({
      session: { name: "Festival", dirty: true, savedAtMs: null, recovery: null },
    });
    let resolveSave!: () => void;
    let rejectSave!: (err: Error) => void;
    let saveAttempt = 0;

    const transport: HostCallTransport = async <M extends HostMethod>(
      method: M
    ): Promise<HostResult<M>> => {
      if (method === "snapshot") return snap as HostResult<M>;
      if (method === "session.save") {
        saveAttempt++;
        await new Promise<void>((resolve, reject) => {
          resolveSave = resolve;
          rejectSave = reject;
        });
        return null as HostResult<M>;
      }
      return null as HostResult<M>;
    };

    const store = new SuperpositionStore({ transport, autoStart: false, allowDemoFallback: false });
    await store.hydrate();

    // 1. Failing save keeps dirty true and shows error.
    const failPromise = store.saveSession();
    expect(store.getState().saving).toBe(true);
    expect(store.getState().snapshot?.session.dirty).toBe(true);
    rejectSave(new HostError("disk full"));
    const failRes = await failPromise;
    expect(failRes.ok).toBe(false);
    expect(store.getState().saving).toBe(false);
    expect(store.getState().localFault).toContain("disk full");
    expect(store.getState().snapshot?.session.dirty).toBe(true);

    // 2. Concurrent edit while save is in flight: host still reports dirty: true after save.
    const concurrentPromise = store.saveSession();
    expect(saveAttempt).toBe(2);
    snap = {
      ...snap,
      revision: snap.revision + 1,
      session: { ...snap.session, dirty: true, savedAtMs: Date.now() },
      status: "Session saved",
    };
    resolveSave();
    const okRes = await concurrentPromise;
    expect(okRes.ok).toBe(true);
    expect(store.getState().snapshot?.session.dirty).toBe(true);

    // 3. Clean save clears dirty when host snapshot confirms dirty: false.
    const cleanPromise = store.saveSession();
    snap = {
      ...snap,
      revision: snap.revision + 1,
      session: { ...snap.session, dirty: false, savedAtMs: Date.now() },
      status: "Session saved",
    };
    resolveSave();
    await cleanPromise;
    expect(store.getState().snapshot?.session.dirty).toBe(false);
    expect(store.getState().localFault).toBeNull();
    store.dispose();
  });

  it("applies sidechain via slot.setSidechain and keeps current source on cancel", async () => {
    let snap = makeSnapshot();
    const sidechainCalls: Array<HostParams<"slot.setSidechain">> = [];

    const transport: HostCallTransport = async <M extends HostMethod>(
      method: M,
      params?: HostParams<M>
    ): Promise<HostResult<M>> => {
      if (method === "snapshot") return snap as HostResult<M>;
      if (method === "slot.setSidechain") {
        const p = params as HostParams<"slot.setSidechain">;
        sidechainCalls.push(p);
        snap = {
          ...snap,
          revision: snap.revision + 1,
          racks: snap.racks.map((r) =>
            r.id !== p.rackId
              ? r
              : {
                  ...r,
                  slots: r.slots.map((sl) =>
                    sl.id !== p.slotId
                      ? sl
                      : {
                          ...sl,
                          sidechain: p.source,
                          sidechainLabel:
                            p.source?.kind === "rack"
                              ? "SC Kick"
                              : p.source?.kind === "input"
                                ? `SC in ${p.source.left + 1}-${p.source.right + 1}`
                                : null,
                        }
                  ),
                }
          ),
        };
        return null as HostResult<M>;
      }
      return null as HostResult<M>;
    };

    const store = new SuperpositionStore({ transport, autoStart: false, allowDemoFallback: false });
    await store.hydrate();
    store.setScreen("rack");

    render(
      <StoreProvider store={store}>
        <App />
      </StoreProvider>
    );

    // Open sidechain overlay, switch to None, then Cancel -> no host call, source unchanged.
    fireEvent.click(screen.getByRole("button", { name: "SC in 3-4" }));
    expect(screen.getByTestId("overlay-sidechain")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "None" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByTestId("overlay-sidechain")).toBeNull();
    expect(sidechainCalls).toHaveLength(0);
    expect(store.getState().snapshot?.racks[0].slots[0].sidechainLabel).toBe("SC in 3-4");

    // Re-open, choose Rack Output (Kick), and Apply -> calls slot.setSidechain and updates UI.
    fireEvent.click(screen.getByRole("button", { name: "SC in 3-4" }));
    fireEvent.click(screen.getByRole("button", { name: "Rack Output" }));
    fireEvent.change(screen.getByLabelText("Sidechain source rack"), {
      target: { value: "rack-2" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));

    await waitFor(() => {
      expect(screen.queryByTestId("overlay-sidechain")).toBeNull();
    });
    expect(sidechainCalls).toEqual([
      { rackId: "rack-1", slotId: "slot-1", source: { kind: "rack", rackId: "rack-2" } },
    ]);
    expect(screen.getByRole("button", { name: "SC Kick" })).toBeTruthy();
    store.dispose();
  });

  it("edits scene name, fade, racks, and parameters via scene.edit and discards on cancel", async () => {
    let snap = makeSnapshot();
    const editCalls: Array<HostParams<"scene.edit">> = [];
    const paramChoices: ParameterChoice[] = [
      {
        rackId: "rack-1",
        slotId: "slot-1",
        parameterId: "0",
        label: "Threshold",
        location: "Lead Vox, Pro-C 2",
        value: 0.4,
        transition: "ramp",
        selected: true,
      },
      {
        rackId: "rack-1",
        slotId: "slot-1",
        parameterId: "1",
        label: "Ratio",
        location: "Lead Vox, Pro-C 2",
        value: 0.25,
        transition: "step",
        selected: false,
      },
    ];

    const transport: HostCallTransport = async <M extends HostMethod>(
      method: M,
      params?: HostParams<M>
    ): Promise<HostResult<M>> => {
      if (method === "snapshot") return snap as HostResult<M>;
      if (method === "scene.parameters") return paramChoices as HostResult<M>;
      if (method === "scene.edit") {
        const p = params as HostParams<"scene.edit">;
        editCalls.push(p);
        snap = {
          ...snap,
          revision: snap.revision + 1,
          scenes: snap.scenes.map((sc) =>
            sc.id === p.sceneId
              ? {
                  ...sc,
                  name: p.name ?? sc.name,
                  transitionMs: p.transitionMs ?? sc.transitionMs,
                  rackIds: p.rackIds ?? sc.rackIds,
                  parameterCount: p.parameters?.length ?? sc.parameterCount,
                }
              : sc
          ),
        };
        return null as HostResult<M>;
      }
      return null as HostResult<M>;
    };

    const store = new SuperpositionStore({ transport, autoStart: false, allowDemoFallback: false });
    await store.hydrate();

    render(
      <StoreProvider store={store}>
        <App />
      </StoreProvider>
    );

    // Open scene editor, modify name, then Cancel -> discarded without calling scene.edit.
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    await waitFor(() => expect(screen.getByText("Threshold")).toBeTruthy());
    fireEvent.change(screen.getByLabelText("Scene name"), { target: { value: "Discarded" } });
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(editCalls).toHaveLength(0);

    // Re-open, edit name, fade, rack selection, and parameter scope, then Apply.
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    await waitFor(() => expect(screen.getByText("Ratio")).toBeTruthy());
    fireEvent.change(screen.getByLabelText("Scene name"), { target: { value: "Chorus" } });
    fireEvent.change(screen.getByLabelText("Scene fade ms"), { target: { value: "500" } });
    fireEvent.click(screen.getByRole("checkbox", { name: /Ratio/ }));
    fireEvent.click(screen.getByRole("checkbox", { name: /Kick/ }));
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));

    await waitFor(() => {
      expect(screen.queryByTestId("overlay-scene-editor")).toBeNull();
    });
    expect(editCalls).toHaveLength(1);
    expect(editCalls[0]).toMatchObject({
      sceneId: "scene-1",
      name: "Chorus",
      transitionMs: 500,
      rackIds: ["rack-1"],
      parameters: [
        { rackId: "rack-1", slotId: "slot-1", parameterId: "0", transition: "ramp" },
        { rackId: "rack-1", slotId: "slot-1", parameterId: "1", transition: "step" },
      ],
    });
    store.dispose();
  });

  it("refetches snapshot on meter revision advance and skips refetch when revision is unchanged", async () => {
    let snap = makeSnapshot({ revision: 5 });
    let meterReply: Meters = {
      revision: 5,
      windowsVersion: 0,
      online: true,
      cpuLoad: 0.22,
      deadlineMisses: 0,
      racks: [
        {
          rackId: "rack-1",
          input: [0.5, 0.5],
          output: [0.25, 0.25],
          inputClipped: false,
          outputClipped: false,
        },
      ],
    };
    const snapshotSpy = vi.fn(() => snap);

    const transport: HostCallTransport = async <M extends HostMethod>(
      method: M
    ): Promise<HostResult<M>> => {
      if (method === "snapshot") return snapshotSpy() as HostResult<M>;
      if (method === "meters") return meterReply as HostResult<M>;
      return null as HostResult<M>;
    };

    const store = new SuperpositionStore({ transport, autoStart: false, allowDemoFallback: false });
    await store.hydrate();
    expect(snapshotSpy).toHaveBeenCalledTimes(1);

    await act(async () => {
      await store.pollMetersOnce();
    });
    expect(snapshotSpy).toHaveBeenCalledTimes(1);
    expect(spMeterBus.getTelemetry().cpuLoad).toBeCloseTo(0.22);

    snap = makeSnapshot({ revision: 6, status: "Rack renamed" });
    meterReply = { ...meterReply, revision: 6 };
    await act(async () => {
      await store.pollMetersOnce();
    });
    expect(snapshotSpy).toHaveBeenCalledTimes(2);
    expect(store.getState().snapshot?.status).toBe("Rack renamed");
    store.dispose();
  });
});
