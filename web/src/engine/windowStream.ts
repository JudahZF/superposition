/**
 * Typed client for streamed windows (`apps/superposition/src/host/windows.rs`).
 *
 * On Linux, plug-in editors, Windows installers and licence managers draw on the engine's private
 * display. The engine streams their pixels; this client lists the windows, fetches their frames
 * as raw RGBA, and sends input back.
 *
 * Poll `meters` as usual. When `windowsVersion` moves, call {@link listWindows}. A window's
 * `version` moves when its pixels change; {@link fetchWindowFrame} then gets them. Frames never
 * travel as JSON: the desktop window reads them from the `spwin` URI scheme, a browser or
 * `--connect` window from the serving engine's `GET /window/<id>/frame`.
 */

import { useSyncExternalStore } from "react";
import { hostCall } from "./hostApi";

/** `popup`: a menu, tooltip or drop-down; place it at its offset from `parentId`. */
export type StreamedWindowKind = "normal" | "popup";

export interface StreamedWindowInfo {
  id: number;
  kind: StreamedWindowKind;
  /** May be empty. */
  title: string;
  /** Position on the private display, in pixels. Only offsets between windows mean anything. */
  x: number;
  y: number;
  width: number;
  height: number;
  /** The window a popup or dialog belongs to. */
  parentId: number | null;
  /** The plug-in slot whose editor this is; `null` for installers, dialogs and popups. */
  rackId: string | null;
  slotId: string | null;
  /** Moves when the pixels change; 0 until the first frame. */
  version: number;
}

export type StreamedPointerButton = "left" | "middle" | "right" | "back" | "forward";

/** Positions are window pixels; wheel deltas are CSS pixels, positive down and right. */
export type WindowInputEvent =
  | { type: "pointerMove"; x: number; y: number }
  | { type: "pointerDown"; x: number; y: number; button: StreamedPointerButton }
  | { type: "pointerUp"; x: number; y: number; button: StreamedPointerButton }
  | { type: "wheel"; x: number; y: number; dx: number; dy: number }
  /** A DOM `KeyboardEvent.key`: a named key such as `Enter` or `Shift`, or one character. */
  | { type: "key"; key: string; down: boolean }
  /** Typed text. Send it instead of, not as well as, the key that produced it. */
  | { type: "text"; text: string };

declare module "./hostApi" {
  interface HostMethods {
    "window.list": { params: Record<string, never>; result: { windows: StreamedWindowInfo[] } };
    "window.input": { params: { windowId: number; event: WindowInputEvent }; result: null };
    /** An editor closes through its worker; any other window is asked to close. */
    "window.close": { params: { windowId: number }; result: null };
  }
  interface Meters {
    /** Moves when streamed windows open, change, close, or draw. */
    windowsVersion: number;
  }
}

export async function listWindows(): Promise<StreamedWindowInfo[]> {
  return (await hostCall("window.list")).windows;
}

export async function closeWindow(windowId: number): Promise<void> {
  await hostCall("window.close", { windowId });
}

interface FrameTransportWindow {
  __TAURI_INTERNALS__?: { convertFileSrc?: (path: string, protocol?: string) => string };
  __SUPERPOSITION_TRANSPORT__?: "http";
}

/** The frame endpoint's origin: the `spwin` scheme in the desktop window, else same-origin. */
function frameOrigin(): string {
  const host = window as Window & FrameTransportWindow;
  if (host.__SUPERPOSITION_TRANSPORT__ === "http") return "";
  const convert = host.__TAURI_INTERNALS__?.convertFileSrc;
  // `convertFileSrc("", scheme)` is the scheme's root (`http://spwin.localhost/` under CEF).
  return convert ? convert("", "spwin").replace(/\/$/, "") : "";
}

export function windowFrameUrl(windowId: number, have?: number): string {
  const query = have === undefined ? "" : `?have=${have}`;
  return `${frameOrigin()}/window/${windowId}/frame${query}`;
}

export interface WindowFrame {
  width: number;
  height: number;
  version: number;
  /** Opaque RGBA8 rows, top to bottom; ready for `ImageData`. */
  pixels: Uint8ClampedArray<ArrayBuffer>;
}

/** Width `u32`, height `u32`, version `u64`, little-endian. */
const FRAME_HEADER_BYTES = 16;

/**
 * Fetches a window's pixels. Resolves `null` when `have` is already current (204) or the window
 * is gone (404).
 */
export async function fetchWindowFrame(
  windowId: number,
  have?: number,
  signal?: AbortSignal,
): Promise<WindowFrame | null> {
  const response = await fetch(windowFrameUrl(windowId, have), { signal, cache: "no-store" });
  if (response.status === 204 || response.status === 404) return null;
  if (!response.ok) throw new Error(`window ${windowId} frame failed with HTTP ${response.status}`);
  const buffer = await response.arrayBuffer();
  if (buffer.byteLength < FRAME_HEADER_BYTES) throw new Error(`window ${windowId} frame is truncated`);
  const header = new DataView(buffer, 0, FRAME_HEADER_BYTES);
  const width = header.getUint32(0, true);
  const height = header.getUint32(4, true);
  const version = Number(header.getBigUint64(8, true));
  const pixels = new Uint8ClampedArray(buffer, FRAME_HEADER_BYTES);
  if (pixels.length !== width * height * 4) {
    throw new Error(`window ${windowId} frame does not match its ${width}x${height} size`);
  }
  return { width, height, version, pixels };
}

/**
 * Returns a sender that delivers one window's input in order, one host call at a time. While a
 * call is in flight, pointer moves collapse to the newest and wheel deltas add up, so a fast
 * pointer never queues stale motion.
 */
export function windowInputSender(windowId: number): (event: WindowInputEvent) => void {
  const queue: WindowInputEvent[] = [];
  let sending = false;

  const drain = async () => {
    sending = true;
    for (let event = queue.shift(); event; event = queue.shift()) {
      // A window that closed mid-gesture refuses input; nothing to recover.
      await hostCall("window.input", { windowId, event }).catch(() => undefined);
    }
    sending = false;
  };

  return (event) => {
    const last = queue.at(-1);
    if (last?.type === "pointerMove" && event.type === "pointerMove") {
      queue[queue.length - 1] = event;
    } else if (last?.type === "wheel" && event.type === "wheel") {
      queue[queue.length - 1] = { ...event, dx: last.dx + event.dx, dy: last.dy + event.dy };
    } else {
      queue.push(event);
    }
    if (!sending) void drain();
  };
}

/**
 * The open streamed windows, kept outside the main store: versions move on every draw, and only
 * the components that show windows should re-render for that.
 */
let windows: readonly StreamedWindowInfo[] = [];
let syncedVersion: number | undefined;
let listing = false;
const listeners = new Set<() => void>();

/**
 * Refreshes the window list when the engine's `windowsVersion` has moved. Called from the meter
 * poll, so a failed refresh is retried on the next tick.
 */
export async function syncStreamedWindows(
  windowsVersion: number,
  list: () => Promise<StreamedWindowInfo[]> = listWindows,
): Promise<void> {
  if (listing || windowsVersion === syncedVersion) return;
  listing = true;
  try {
    windows = await list();
    syncedVersion = windowsVersion;
    for (const listener of listeners) listener();
  } finally {
    listing = false;
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useStreamedWindows(): readonly StreamedWindowInfo[] {
  return useSyncExternalStore(subscribe, () => windows);
}

/** The top-level window a popup belongs to, following `parentId` up the chain. */
export function rootWindow(
  window: StreamedWindowInfo,
  all: readonly StreamedWindowInfo[],
): StreamedWindowInfo {
  let current = window;
  for (let depth = 0; current.parentId !== null && depth < all.length; depth += 1) {
    const parent = all.find((candidate) => candidate.id === current.parentId);
    if (!parent) break;
    current = parent;
  }
  return current;
}
