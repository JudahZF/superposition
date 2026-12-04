import type { Snapshot } from "@/engine/hostApi";

export type SpScreen = "overview" | "rack" | "setup";
export type SetupTab = "audio" | "midi" | "plugins" | "diagnostics";

export type HostSyncState = "hydrating" | "ready" | "error";
export type StoreMode = "host" | "demo";

export type SpOverlay =
  | { kind: "none" }
  | { kind: "plugin-picker"; rackId: string }
  | { kind: "route"; rackId: string }
  | { kind: "sidechain"; rackId: string; slotId: string }
  | { kind: "scene-editor"; sceneId: string }
  | { kind: "page-editor"; pageId: string };

export interface StoreState {
  mode: StoreMode;
  syncState: HostSyncState;
  connectionError: string | null;
  snapshot: Snapshot | null;
  /** Local view-only state (not persisted on host). */
  screen: SpScreen;
  setupTab: SetupTab;
  activePageId: string | null;
  selectedRackId: string;
  selectedSlotIndex: number;
  overlay: SpOverlay;
  /** Transient client-side operation feedback. */
  saving: boolean;
  scanning: boolean;
  engineBusy: boolean;
  localStatus: string | null;
  localFault: string | null;
}

export interface ActionResult<T = unknown> {
  ok: boolean;
  result?: T;
  error?: string;
}
