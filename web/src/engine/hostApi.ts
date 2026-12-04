/**
 * Typed client for the Superposition host API (`apps/superposition/src/host/api.rs`).
 *
 * The desktop window calls the host over Tauri IPC (`host_call`). A browser, or a `--connect`
 * window, calls the serving engine's `POST /api/call` on the page's own origin.
 *
 * Poll `meters` at about 30 Hz and refetch `snapshot` only when its `revision` changes. Every
 * other method changes the session and the running engine together and moves the revision.
 */

export type SlotState =
  | "ready"
  | "bypassed"
  /** The worker is restarting after a fault (slots). */
  | "loading"
  /** The worker is restarting after a fault (racks). */
  | "recovering"
  /** No worker, or audio is stopped. */
  | "not-loaded"
  /** Not installed, or its worker could not load it. */
  | "missing"
  /** Recovery failed; the rack plays dry. */
  | "failed";

export type EngineState = "offline" | "online" | "reconnecting";
export type Platform = "native" | "windows";
export type SceneParameterTransition = "ramp" | "step";

/** Zero-based device channels. */
export type PhysicalChannels =
  | { kind: "mono"; channel: number }
  | { kind: "stereo"; left: number; right: number };

export interface RackChannelRoute {
  /** `null`: an instrument rack with no audio input. */
  input: PhysicalChannels | null;
  output: PhysicalChannels;
}

export type SidechainSource =
  /** A stereo pair of the input device, zero-based, same block. */
  | { kind: "input"; left: number; right: number }
  /** Another rack's post-fader output, one block late. */
  | { kind: "rack"; rackId: string };

export interface SlotAddress {
  rackId: string;
  slotId: string;
}

export interface SlotView {
  id: string;
  /** Class ID and bundle fingerprint of the slot's build. */
  buildId: string;
  classId: string;
  name: string;
  vendor: string;
  /** Platform of the installed build with this fingerprint; `null` when not installed. */
  platform: Platform | null;
  bypassed: boolean;
  sidechain: SidechainSource | null;
  /** `SC Drums` or `SC in 7-8`. */
  sidechainLabel: string | null;
  sidechainCapable: boolean;
  state: SlotState;
  editorOpen: boolean;
  previewCapturedAtMs: number | null;
}

export interface RackView {
  id: string;
  name: string;
  route: RackChannelRoute;
  inputLabel: string;
  outputLabel: string;
  /** The route only uses channels the selected devices have. */
  routeFits: boolean;
  gainDb: number;
  muted: boolean;
  bypassed: boolean;
  state: SlotState;
  latencySamples: number | null;
  /** Runs Windows plug-ins under Wine and is heard one buffer late. */
  pipelined: boolean;
  /** Latency beyond the dry-delay limit: dry bypass and fallback are silent. */
  overDryLimit: boolean;
  restarts: number;
  restartFailed: boolean;
  hostUpdateRequested: boolean;
  deadlineMisses: number | null;
  protocolRejections: number | null;
  slots: SlotView[];
}

export interface SessionView {
  name: string;
  dirty: boolean;
  savedAtMs: number | null;
  /** Pending after an unclean shutdown until restored or discarded. */
  recovery: { recoveredAtMs: number; explicitSavedAtMs: number | null } | null;
}

export interface EngineView {
  state: EngineState;
  outputDevice: string | null;
  inputDevice: string | null;
  sampleRateHz: number;
  bufferFrames: number;
  bufferLatencyMs: number;
  /** Callback load as a fraction of the block period; `null` while offline. */
  cpuLoad: number | null;
  deadlineMisses: number | null;
  restarts: number;
}

export interface DeviceView {
  id: string;
  name: string;
  channels: number;
}

export interface AudioView {
  outputs: DeviceView[];
  inputs: DeviceView[];
  selectedOutputId: string | null;
  selectedInputId: string | null;
  /** Buffer sizes both selected devices support. */
  bufferChoices: number[];
  sampleRateChoices: number[];
  /** The saved output's name while it is not connected. */
  savedOutputMissing: string | null;
}

export interface MidiView {
  ports: { id: string; name: string }[];
  selectedPortId: string | null;
  learnArmed: boolean;
  /** `Rack, Plug-in, Parameter` once a control was touched while armed. */
  learnTarget: string | null;
  mappings: { id: string; channel: number; controller: number; target: string }[];
}

export interface PageView {
  id: string;
  name: string;
  rackIds: string[];
}

export interface SceneView {
  id: string;
  name: string;
  transitionMs: number;
  /** Racks whose gain, mute, and bypass the scene recalls. */
  rackIds: string[];
  parameterCount: number;
}

export interface CatalogEntry {
  /** Pass to `slot.add`. A native and a Windows build of one class differ here. */
  buildId: string;
  classId: string;
  name: string;
  vendor: string;
  version: string;
  platform: Platform;
  sidechainCapable: boolean;
}

export interface PluginsView {
  catalog: CatalogEntry[];
  unavailable: { name: string; vendor: string; reason: string }[];
  /** `fingerprint` is `algorithm:digest`; pass it to `plugin.retryQuarantined`. */
  quarantined: { fingerprint: string; name: string; failures: number }[];
  /** Entries scanned before sidechain detection; a rescan refreshes them. */
  staleEntries: number;
  lastScanAtMs: number | null;
  windowsAvailable: boolean;
}

export interface TunnelSettings {
  name: string;
  /** `address/prefix`, for example `10.0.0.20/24`. */
  pathA: string;
  /** `address/prefix`, or empty for one path. */
  pathB: string;
  /** Channels each way, 1–64. */
  channels: number;
}

export interface TunnelStatus {
  settings: TunnelSettings;
  /** `tunnel:<name>` while the device runs. */
  deviceId: string | null;
  sampleRateHz: number | null;
  ptpLocked: boolean;
  addedLatencyFrames: number | null;
}

export interface Snapshot {
  revision: number;
  session: SessionView;
  status: string;
  fault: string | null;
  engine: EngineView;
  audio: AudioView;
  midi: MidiView;
  racks: RackView[];
  pages: PageView[];
  scenes: SceneView[];
  activeSceneId: string | null;
  fadeMs: number;
  hotPlugins: SlotAddress[];
  plugins: PluginsView;
  diagnostics: string[];
  /** Linux only. */
  tunnel: TunnelStatus | null;
}

/** Peaks and clipping since the previous `meters` call, left then right. */
export interface RackMeter {
  rackId: string;
  input: [number, number];
  output: [number, number];
  inputClipped: boolean;
  outputClipped: boolean;
}

export interface Meters {
  revision: number;
  online: boolean;
  cpuLoad: number | null;
  deadlineMisses: number | null;
  racks: RackMeter[];
}

export interface ParameterChoice {
  rackId: string;
  slotId: string;
  parameterId: string;
  label: string;
  /** `Rack, Plug-in`. */
  location: string;
  value: number;
  transition: SceneParameterTransition;
  /** In the scene's scope, or a default pick for a new capture. */
  selected: boolean;
}

export interface SceneParameterRef {
  rackId: string;
  slotId: string;
  parameterId: string;
  /** Default `ramp`. */
  transition?: SceneParameterTransition;
}

export interface SceneScope {
  name?: string;
  transitionMs?: number;
  /** Racks whose controls the scene recalls. A new scene defaults to every rack. */
  rackIds?: string[];
  /** Parameters the scene recalls. A new scene defaults to none. */
  parameters?: SceneParameterRef[];
}

type Empty = Record<string, never>;

/** Params and result of every host method. */
export interface HostMethods {
  snapshot: { params: Empty; result: Snapshot };
  meters: { params: Empty; result: Meters };
  "session.save": { params: Empty; result: null };
  "session.restoreRecovery": { params: Empty; result: null };
  "session.discardRecovery": { params: Empty; result: null };
  "fault.dismiss": { params: Empty; result: null };
  "engine.start": { params: Empty; result: null };
  "engine.stop": { params: Empty; result: null };
  "audio.refreshDevices": { params: Empty; result: null };
  "audio.setDevices": { params: { outputId: string; inputId: string | null }; result: null };
  "audio.setBufferFrames": { params: { frames: number }; result: null };
  "audio.setSampleRate": { params: { sampleRateHz: number }; result: null };
  "midi.refreshPorts": { params: Empty; result: null };
  "midi.setPort": { params: { portId: string | null }; result: null };
  "midi.armLearn": { params: Empty; result: null };
  "midi.cancelLearn": { params: Empty; result: null };
  "midi.removeMapping": { params: { mappingId: string }; result: null };
  "rack.add": { params: { pageId?: string }; result: { rackId: string } };
  "rack.remove": { params: { rackId: string }; result: null };
  "rack.move": { params: { rackId: string; toIndex: number }; result: null };
  "rack.setControls": {
    params: { rackId: string; gainDb?: number; muted?: boolean; bypassed?: boolean };
    result: null;
  };
  "rack.rename": { params: { rackId: string; name: string }; result: null };
  "rack.setRoute": { params: { rackId: string } & RackChannelRoute; result: null };
  "rack.load": { params: { rackId: string }; result: null };
  "rack.retryRestart": { params: { rackId: string }; result: null };
  "slot.add": { params: { rackId: string; buildId: string }; result: { slotId: string } };
  "slot.remove": { params: SlotAddress; result: null };
  "slot.swap": { params: { rackId: string; from: number; to: number }; result: null };
  "slot.setBypass": { params: SlotAddress & { bypassed: boolean }; result: null };
  "slot.setSidechain": { params: SlotAddress & { source: SidechainSource | null }; result: null };
  "slot.setPinned": { params: SlotAddress & { pinned: boolean }; result: null };
  "editor.open": { params: SlotAddress; result: null };
  "editor.close": { params: SlotAddress; result: null };
  "page.add": { params: { name?: string; rackIds?: string[] }; result: { pageId: string } };
  "page.remove": { params: { pageId: string }; result: null };
  "page.rename": { params: { pageId: string; name: string }; result: null };
  "page.setRack": { params: { pageId: string; rackId: string; included: boolean }; result: null };
  "scene.parameters": { params: { sceneId?: string }; result: ParameterChoice[] };
  "scene.capture": { params: SceneScope; result: { sceneId: string } };
  "scene.edit": { params: SceneScope & { sceneId: string }; result: null };
  "scene.update": { params: { sceneId: string }; result: null };
  "scene.recall": { params: { sceneId: string }; result: null };
  "scene.setFade": { params: { fadeMs: number }; result: null };
  "plugin.scan": { params: Empty; result: { bundles: number } };
  "plugin.retryQuarantined": { params: { fingerprint: string }; result: null };
  "windows.runProgram": { params: { path: string }; result: null };
  /** Linux only. */
  "tunnel.start": { params: TunnelSettings; result: null };
  /** Linux only. */
  "tunnel.stop": { params: Empty; result: null };
}

export type HostMethod = keyof HostMethods;
export type HostParams<M extends HostMethod> = HostMethods[M]["params"];
export type HostResult<M extends HostMethod> = HostMethods[M]["result"];

/** A host method failed; `message` is the operator-facing reason. */
export class HostError extends Error {
  override name = "HostError";
}

type TauriInvoke = <R>(command: string, payload?: Record<string, unknown>) => Promise<R>;

interface HostWindow {
  __TAURI_INTERNALS__?: { invoke?: TauriInvoke };
  /** Set by `--connect`: its window has no IPC and calls the served host over HTTP. */
  __SUPERPOSITION_TRANSPORT__?: "http";
}

function tauriInvoke(): TauriInvoke | null {
  if (typeof window === "undefined") return null;
  const host = window as Window & HostWindow;
  if (host.__SUPERPOSITION_TRANSPORT__ === "http") return null;
  return host.__TAURI_INTERNALS__?.invoke ?? null;
}

/** Whether the page can reach a host: desktop IPC, or a served engine's origin. */
export function hostAvailable(): boolean {
  return tauriInvoke() !== null || typeof fetch === "function";
}

function errorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return String(error);
}

/** Calls one host method. Rejects with a {@link HostError} when the host refuses it. */
export async function hostCall<M extends HostMethod>(
  method: M,
  ...[params]: Empty extends HostParams<M> ? [params?: HostParams<M>] : [params: HostParams<M>]
): Promise<HostResult<M>> {
  const payload = params ?? {};
  const invoke = tauriInvoke();
  if (invoke) {
    try {
      return await invoke<HostResult<M>>("host_call", { method, params: payload });
    } catch (error) {
      throw new HostError(errorMessage(error));
    }
  }
  const response = await fetch("/api/call", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ method, params: payload }),
  });
  const body: unknown = await response.json().catch(() => null);
  if (!response.ok) {
    const message =
      typeof body === "object" && body !== null && "error" in body && typeof body.error === "string"
        ? body.error
        : `host call ${method} failed with HTTP ${response.status}`;
    throw new HostError(message);
  }
  return body as HostResult<M>;
}
