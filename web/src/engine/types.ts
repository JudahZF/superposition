import type { SlotStateTone } from "@/components/ui/primitives";

export type SpScreen = "overview" | "rack" | "setup";
export type SetupTab = "audio" | "midi" | "plugins" | "diagnostics";

export interface PluginSlot {
  id: string;
  pluginUniqueId?: string;
  name: string;
  vendor: string;
  platform: "native" | "windows";
  state: SlotStateTone;
  bypassed: boolean;
  sidechain: string | null;
  previewAge: string;
  accentHue: string;
  editorOpen: boolean;
  editorPoppedOut: boolean;
  latencySamples: number;
}

export interface Rack {
  id: string;
  index: number;
  name: string;
  inputLabel: string;
  outputLabel: string;
  routeWarning: boolean;
  gainDb: number;
  muted: boolean;
  bypassed: boolean;
  pipelined: boolean;
  /** Always 8 slots (`MAX_SLOTS_PER_RACK = 8`). */
  slots: (PluginSlot | null)[];
}

export interface RackPage {
  id: string;
  index: number;
  name: string;
  rackIds: string[];
}

export interface HotPluginPin {
  rackId: string;
  slotIndex: number;
}

export interface SceneRackSnapshot {
  gainDb: number;
  muted: boolean;
  bypassed: boolean;
  slotBypasses: boolean[];
}

export interface SpScene {
  id: string;
  index: number;
  name: string;
  racks: Record<string, SceneRackSnapshot>;
}

export interface CatalogPlugin {
  id: string;
  name: string;
  vendor: string;
  platform: "native" | "windows";
  category: string;
  accentHue: string;
}

export interface SessionState {
  sessionName: string;
  dirty: boolean;
  engineOnline: boolean;
  deviceName: string;
  sampleRateHz: 48000 | 96000;
  bufferFrames: number;
  latencyMs: number;
  cpuLoadPct: number;
  misses: number;
  restarts: number;
  statusMessage: string;
  faultBanner: string | null;
  screen: SpScreen;
  setupTab: SetupTab;
  racks: Rack[];
  pages: RackPage[];
  activePageId: string | null; // null = All racks
  selectedRackId: string;
  selectedSlotIndex: number;
  hotPlugins: HotPluginPin[];
  scenes: SpScene[];
  activeSceneId: string;
  fadeMs: number;
  catalog: CatalogPlugin[];
  overlay:
    | { kind: "none" }
    | { kind: "plugin-picker"; rackId: string; slotIndex: number }
    | { kind: "route"; rackId: string }
    | { kind: "sidechain"; rackId: string; slotIndex: number }
    | { kind: "scene-editor" };
}
