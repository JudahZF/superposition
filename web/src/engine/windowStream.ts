/**
 * Typed client for streamed windows (`apps/superposition/src/host/windows.rs`).
 *
 * On Linux, plug-in editors, Windows installers and licence managers draw on the engine's private
 * display. The engine streams their pixels; this client lists the windows, receives their frames
 * as raw RGBA, and sends input back.
 *
 * Poll `meters` as usual. When `windowsVersion` moves, call {@link listWindows}. For pixels,
 * {@link watchWindowFrames} keeps one connection open for every shown window: the engine sends
 * frames on it the moment a window draws, with only the pixels that changed since the version
 * each has drawn. Frames never travel as JSON. A browser or `--connect` window reads them from the
 * serving engine's `GET /window/stream`, the desktop window from the same stream on the engine's
 * token-guarded loopback port. Without that port, the desktop falls back to its `spwin` URI
 * scheme's `GET /window/frames`, one waiting request per reply.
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
    /** Moves when streamed windows open, change, or close; not when they draw. */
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
  /** The desktop engine's loopback `/window/stream` URL, with its token; `null` without one. */
  __SUPERPOSITION_FRAME_STREAM__?: string | null;
}

/** The frame endpoint's origin: the `spwin` scheme in the desktop window, else same-origin. */
function frameOrigin(): string {
  const host = window as Window & FrameTransportWindow;
  if (host.__SUPERPOSITION_TRANSPORT__ === "http") return "";
  const convert = host.__TAURI_INTERNALS__?.convertFileSrc;
  // `convertFileSrc("", scheme)` is the scheme's root (`http://spwin.localhost/` under CEF).
  return convert ? convert("", "spwin").replace(/\/$/, "") : "";
}

/**
 * Where frames stream from: the desktop engine's loopback port or the serving engine. `null`
 * means the `spwin` scheme, which cannot stream and answers one waiting request at a time.
 */
function frameStreamUrl(): string | null {
  const host = window as Window & FrameTransportWindow;
  if (host.__SUPERPOSITION_FRAME_STREAM__) return host.__SUPERPOSITION_FRAME_STREAM__;
  return frameOrigin() === "" ? "/window/stream" : null;
}

/** Changed pixels at (`x`, `y`) in the window. */
export interface WindowFrameRect {
  x: number;
  y: number;
  width: number;
  height: number;
  /** `width * height` opaque RGBA8 pixels, rows top to bottom; ready for `ImageData`. */
  pixels: Uint8ClampedArray<ArrayBuffer>;
}

export interface WindowFrame {
  windowId: number;
  width: number;
  height: number;
  version: number;
  /**
   * What changed since the version the request named, drawn over it in order. Without a usable
   * version this is one rectangle covering the whole window.
   */
  rects: WindowFrameRect[];
}

/** Window ID `u32`, then width `u32`, height `u32`, version `u64`, rectangle count `u32`. */
const FRAME_HEADER_BYTES = 24;
/** x, y, width, height, each `u16` little-endian. */
const RECT_HEADER_BYTES = 8;
/** Wait after a failed frame request before the next. */
const FRAME_RETRY_MS = 250;
/** Most windows one frames request may name; the engine refuses more (`MAX_WATCHED_WINDOWS`). */
const MAX_WATCHED_WINDOWS = 64;

/**
 * Asks for what changed in each window since the version `have` maps it to (0: none). The engine
 * holds the request until one of them draws, or about a second (then this resolves `[]`).
 */
export async function fetchWindowFrames(
  have: ReadonlyMap<number, number>,
  signal?: AbortSignal,
): Promise<WindowFrame[]> {
  const query = [...have].map(([windowId, version]) => `${windowId}.${version}`).join(",");
  const response = await fetch(`${frameOrigin()}/window/frames?have=${query}`, {
    signal,
    cache: "no-store",
  });
  if (response.status === 204) return [];
  if (!response.ok) throw new Error(`window frames failed with HTTP ${response.status}`);
  return parseFrames(await response.arrayBuffer());
}

function parseFrames(buffer: ArrayBuffer): WindowFrame[] {
  const view = new DataView(buffer);
  const frames: WindowFrame[] = [];
  let at = 0;
  while (at < buffer.byteLength) {
    if (at + FRAME_HEADER_BYTES > buffer.byteLength) throw new Error("window frames are truncated");
    const windowId = view.getUint32(at, true);
    const width = view.getUint32(at + 4, true);
    const height = view.getUint32(at + 8, true);
    const version = Number(view.getBigUint64(at + 12, true));
    const count = view.getUint32(at + 20, true);
    at += FRAME_HEADER_BYTES;
    const rects: WindowFrameRect[] = [];
    for (let index = 0; index < count; index += 1) {
      if (at + RECT_HEADER_BYTES > buffer.byteLength) break;
      const [x, y, w, h] = [0, 2, 4, 6].map((offset) => view.getUint16(at + offset, true));
      at += RECT_HEADER_BYTES;
      const bytes = w * h * 4;
      if (w === 0 || h === 0 || x + w > width || y + h > height || at + bytes > buffer.byteLength) {
        break;
      }
      rects.push({ x, y, width: w, height: h, pixels: new Uint8ClampedArray(buffer, at, bytes) });
      at += bytes;
    }
    if (rects.length !== count) {
      throw new Error(`window ${windowId} frame does not match its ${width}x${height} size`);
    }
    frames.push({ windowId, width, height, version, rects });
  }
  return frames;
}

/**
 * Draws a frame. Returns `false` when it could not, such as changed pixels for a canvas of another
 * size; the next request then asks for the whole window.
 */
export type FrameDrawer = (frame: WindowFrame) => boolean;

interface FrameWatcher {
  windowId: number;
  /** The version drawn; 0 for none. */
  have: number;
  draw: FrameDrawer;
}

const watchers = new Set<FrameWatcher>();
let frameRequests: AbortController | null = null;

/**
 * Calls `draw` with each new frame of `windowId` until the returned function is called. Every
 * watched window shares one connection, restarted when the set changes.
 */
export function watchWindowFrames(windowId: number, draw: FrameDrawer): () => void {
  const watcher: FrameWatcher = { windowId, have: 0, draw };
  watchers.add(watcher);
  restartFrameRequests();
  return () => {
    watchers.delete(watcher);
    restartFrameRequests();
  };
}

function restartFrameRequests(): void {
  frameRequests?.abort();
  frameRequests = watchers.size > 0 ? new AbortController() : null;
  if (!frameRequests) return;
  const ids = [...new Set([...watchers].map(({ windowId }) => windowId))];
  for (let at = 0; at < ids.length; at += MAX_WATCHED_WINDOWS) {
    void requestFrames(new Set(ids.slice(at, at + MAX_WATCHED_WINDOWS)), frameRequests.signal);
  }
}

/** Keeps the windows in `group` drawing until `signal` aborts. */
async function requestFrames(group: ReadonlySet<number>, signal: AbortSignal): Promise<void> {
  while (!signal.aborted) {
    try {
      const streamUrl = frameStreamUrl();
      if (streamUrl) await streamFrames(streamUrl, group, signal);
      else drawFrames(await fetchWindowFrames(watchedVersions(group), signal));
    } catch {
      if (signal.aborted) return;
      await new Promise((resolve) => setTimeout(resolve, FRAME_RETRY_MS));
    }
  }
}

/** The drawn version of each watched window in `group`. A window shown twice asks from its older copy. */
function watchedVersions(group: ReadonlySet<number>): Map<number, number> {
  const have = new Map<number, number>();
  for (const { windowId, have: version } of watchers) {
    if (!group.has(windowId)) continue;
    have.set(windowId, Math.min(have.get(windowId) ?? version, version));
  }
  return have;
}

/** Draws each frame for its watchers. Returns `false` when one could not draw. */
function drawFrames(frames: readonly WindowFrame[]): boolean {
  let drewAll = true;
  for (const frame of frames) {
    for (const watcher of watchers) {
      if (watcher.windowId !== frame.windowId) continue;
      const drew = watcher.draw(frame);
      watcher.have = drew ? frame.version : 0;
      drewAll &&= drew;
    }
  }
  return drewAll;
}

/**
 * Reads `GET /window/stream` at `url`: messages of a `u32` length and a frames body (empty ones keep the
 * stream alive), each sent the moment a window draws. The engine tracks what it sent, so when a
 * frame cannot be drawn this returns, and the next stream asks for that window whole.
 */
async function streamFrames(
  url: string,
  group: ReadonlySet<number>,
  signal: AbortSignal,
): Promise<void> {
  const query = [...watchedVersions(group)].map(([windowId, version]) => `${windowId}.${version}`);
  const separator = url.includes("?") ? "&" : "?";
  const response = await fetch(`${url}${separator}have=${query.join(",")}`, {
    signal,
    cache: "no-store",
  });
  if (!response.ok || !response.body) {
    throw new Error(`window stream failed with HTTP ${response.status}`);
  }
  const reader = response.body.getReader();
  try {
    const messageLength = (bytes: Uint8Array) =>
      4 + new DataView(bytes.buffer, bytes.byteOffset, 4).getUint32(0, true);
    // Chunks wait unjoined until the next message is whole, so a large frame is copied once,
    // not once per chunk.
    let chunks: Uint8Array[] = [];
    let buffered = 0;
    let needed = 4;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) throw new Error("the window stream ended");
      chunks.push(value);
      buffered += value.length;
      if (buffered < needed) continue;
      let pending = chunks[0];
      if (chunks.length > 1) {
        pending = new Uint8Array(buffered);
        let at = 0;
        for (const chunk of chunks) {
          pending.set(chunk, at);
          at += chunk.length;
        }
      }
      while (pending.length >= 4 && pending.length >= messageLength(pending)) {
        const length = messageLength(pending);
        const body = pending.slice(4, length).buffer;
        pending = pending.subarray(length);
        if (length > 4 && !drawFrames(parseFrames(body))) return;
      }
      chunks = pending.length > 0 ? [pending] : [];
      buffered = pending.length;
      needed = pending.length >= 4 ? messageLength(pending) : 4;
    }
  } finally {
    void reader.cancel().catch(() => undefined);
  }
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
