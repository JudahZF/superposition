import type { CatalogEntry, RackView, SlotView, Snapshot } from "@/engine/hostApi";

export const DEMO_CATALOG: CatalogEntry[] = [
  {
    buildId: "pro-q4@demo:native",
    classId: "pro-q4",
    name: "Pro-Q 4",
    vendor: "FabFilter",
    version: "4.0",
    platform: "native",
    sidechainCapable: true,
  },
  {
    buildId: "pro-c2@demo:native",
    classId: "pro-c2",
    name: "Pro-C 2",
    vendor: "FabFilter",
    version: "2.1",
    platform: "native",
    sidechainCapable: true,
  },
  {
    buildId: "1176-e@demo:windows",
    classId: "1176-e",
    name: "1176 Rev E",
    vendor: "Universal Audio",
    version: "1.0",
    platform: "windows",
    sidechainCapable: false,
  },
  {
    buildId: "ssl-gbus@demo:windows",
    classId: "ssl-gbus",
    name: "SSL G-Bus",
    vendor: "Solid State Logic",
    version: "2.0",
    platform: "windows",
    sidechainCapable: true,
  },
  {
    buildId: "valhalla-v@demo:native",
    classId: "valhalla-v",
    name: "VintageVerb",
    vendor: "Valhalla DSP",
    version: "4.0",
    platform: "native",
    sidechainCapable: false,
  },
  {
    buildId: "soothe2@demo:windows",
    classId: "soothe2",
    name: "soothe2",
    vendor: "oeksound",
    version: "1.3",
    platform: "windows",
    sidechainCapable: true,
  },
];

function demoSlot(id: string, entry: CatalogEntry, overrides?: Partial<SlotView>): SlotView {
  return {
    id,
    buildId: entry.buildId,
    classId: entry.classId,
    name: entry.name,
    vendor: entry.vendor,
    platform: entry.platform,
    bypassed: false,
    sidechain: null,
    sidechainLabel: null,
    sidechainCapable: entry.sidechainCapable,
    state: "not-loaded",
    editorOpen: false,
    previewCapturedAtMs: null,
    ...overrides,
  };
}

function entryByClass(classId: string): CatalogEntry {
  return DEMO_CATALOG.find((c) => c.classId === classId) ?? DEMO_CATALOG[0];
}

/**
 * Fallback snapshot used ONLY when the web UI is opened without a host
 * (e.g. plain `vite dev` with no `/api/call` endpoint). Clearly labelled Demo; never claims Saved.
 */
export function createDemoSnapshot(): Snapshot {
  const racks: RackView[] = [
    {
      id: "demo-rack-1",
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
      latencySamples: null,
      pipelined: true,
      overDryLimit: false,
      restarts: 0,
      restartFailed: false,
      hostUpdateRequested: false,
      deadlineMisses: null,
      protocolRejections: null,
      slots: [
        demoSlot("demo-slot-1-0", entryByClass("pro-q4")),
        demoSlot("demo-slot-1-1", entryByClass("1176-e")),
        demoSlot("demo-slot-1-2", entryByClass("soothe2"), {
          sidechain: { kind: "input", left: 6, right: 7 },
          sidechainLabel: "SC in 7-8",
        }),
      ],
    },
    {
      id: "demo-rack-2",
      name: "Drum Bus",
      route: {
        input: { kind: "stereo", left: 2, right: 3 },
        output: { kind: "stereo", left: 2, right: 3 },
      },
      inputLabel: "In 3-4",
      outputLabel: "Out 3-4",
      routeFits: true,
      gainDb: -1.5,
      muted: false,
      bypassed: false,
      state: "not-loaded",
      latencySamples: null,
      pipelined: true,
      overDryLimit: false,
      restarts: 0,
      restartFailed: false,
      hostUpdateRequested: false,
      deadlineMisses: null,
      protocolRejections: null,
      slots: [
        demoSlot("demo-slot-2-0", entryByClass("ssl-gbus")),
        demoSlot("demo-slot-2-1", entryByClass("pro-q4")),
      ],
    },
    {
      id: "demo-rack-3",
      name: "Vox Verb",
      route: {
        input: { kind: "stereo", left: 4, right: 5 },
        output: { kind: "stereo", left: 4, right: 5 },
      },
      inputLabel: "In 5-6",
      outputLabel: "Out 5-6",
      routeFits: true,
      gainDb: -4.0,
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
      slots: [demoSlot("demo-slot-3-0", entryByClass("valhalla-v"))],
    },
  ];

  return {
    revision: 1,
    session: {
      name: "Demo Session",
      dirty: true,
      savedAtMs: null,
      recovery: null,
    },
    status: "Demo mode (no host connected) — changes are not saved",
    fault: null,
    engine: {
      state: "offline",
      outputDevice: null,
      inputDevice: null,
      sampleRateHz: 48000,
      bufferFrames: 128,
      bufferLatencyMs: (128 * 1000) / 48000,
      cpuLoad: null,
      deadlineMisses: null,
      restarts: 0,
    },
    audio: {
      outputs: [],
      inputs: [],
      selectedOutputId: null,
      selectedInputId: null,
      bufferChoices: [32, 64, 128, 256],
      sampleRateChoices: [48000, 96000],
      savedOutputMissing: null,
    },
    midi: {
      ports: [],
      selectedPortId: null,
      learnArmed: false,
      learnTarget: null,
      mappings: [],
    },
    racks,
    pages: [
      { id: "demo-page-1", name: "Vocals", rackIds: ["demo-rack-1", "demo-rack-3"] },
      { id: "demo-page-2", name: "Drums", rackIds: ["demo-rack-2"] },
    ],
    scenes: [
      {
        id: "demo-scene-1",
        name: "Verse",
        transitionMs: 250,
        rackIds: racks.map((r) => r.id),
        parameterCount: 0,
      },
    ],
    activeSceneId: "demo-scene-1",
    fadeMs: 250,
    hotPlugins: [
      { rackId: "demo-rack-1", slotId: "demo-slot-1-0" },
      { rackId: "demo-rack-2", slotId: "demo-slot-2-0" },
    ],
    plugins: {
      catalog: DEMO_CATALOG,
      unavailable: [],
      quarantined: [],
      staleEntries: 0,
      lastScanAtMs: null,
      windowsAvailable: false,
    },
    diagnostics: ["Running in browser demo mode without a Superposition host."],
    tunnel: null,
  };
}
