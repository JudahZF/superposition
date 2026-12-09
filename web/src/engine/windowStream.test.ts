import { afterEach, describe, expect, it, vi } from "vitest";
import {
  fetchWindowFrames,
  watchWindowFrames,
  windowInputSender,
  type WindowInputEvent,
} from "./windowStream";

afterEach(() => vi.unstubAllGlobals());

describe("windowStream", () => {
  /** One window's frame as the engine writes it: a 1x1 rectangle at (2, 0) of a 4x1 window. */
  const frameBytes = (windowId: number, version: number, rgba: number[]) => [
    ...[windowId, 0, 0, 0, 4, 0, 0, 0, 1, 0, 0, 0, version, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0],
    ...[2, 0, 0, 0, 1, 0, 1, 0, ...rgba],
  ];

  it("parses every window's changed rectangles from one reply", async () => {
    const body = new Uint8Array([...frameBytes(9, 7, [0, 255, 0, 255]), ...frameBytes(12, 8, [1, 2, 3, 255])]);
    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(new Response(body))
      .mockResolvedValueOnce(new Response(null, { status: 204 }))
      .mockResolvedValueOnce(new Response(body.slice(0, -1)));
    vi.stubGlobal("fetch", fetchMock);
    const have = new Map([
      [9, 6],
      [12, 0],
    ]);

    const frames = await fetchWindowFrames(have);
    expect(frames.map((frame) => ({ ...frame, rects: frame.rects.map((r) => ({ ...r, pixels: [...r.pixels] })) }))).toEqual([
      { windowId: 9, width: 4, height: 1, version: 7, rects: [{ x: 2, y: 0, width: 1, height: 1, pixels: [0, 255, 0, 255] }] },
      { windowId: 12, width: 4, height: 1, version: 8, rects: [{ x: 2, y: 0, width: 1, height: 1, pixels: [1, 2, 3, 255] }] },
    ]);
    expect(await fetchWindowFrames(have)).toEqual([]);
    await expect(fetchWindowFrames(have)).rejects.toThrow("does not match");
    expect(fetchMock.mock.calls.map(([url]) => url)).toEqual(
      Array(3).fill("/window/frames?have=9.6,12.0"),
    );
  });

  it("reads frames from the engine's stream as they arrive, split anywhere", async () => {
    let push: (bytes: number[]) => void = () => {};
    const urls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof fetch>(async (url, init) => {
        urls.push(String(url));
        const body = new ReadableStream<Uint8Array>({
          start(controller) {
            push = (bytes) => controller.enqueue(new Uint8Array(bytes));
            init?.signal?.addEventListener("abort", () => controller.error(new Error("aborted")));
          },
        });
        return new Response(body);
      }),
    );
    const drawn: number[] = [];
    const stop = watchWindowFrames(9, (frame) => {
      drawn.push(frame.version);
      return true;
    });
    await vi.waitFor(() => expect(urls).toEqual(["/window/stream?have=9.0"]));
    const message = (version: number) => {
      const frame = frameBytes(9, version, [0, 255, 0, 255]);
      return [frame.length, 0, 0, 0, ...frame];
    };
    // A heartbeat, then two frames: the first a byte per chunk, the second with a heartbeat in its chunk.
    const bytes = [0, 0, 0, 0, ...message(7)];
    for (const byte of bytes) push([byte]);
    push([...message(8), 0, 0, 0, 0]);
    await vi.waitFor(() => expect(drawn).toEqual([7, 8]));
    stop();
    expect(urls).toHaveLength(1);
  });

  it("splits more windows than the engine takes per request across requests", async () => {
    const requests: { url: string; signal: AbortSignal }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof fetch>((url, init) => {
        const signal = init?.signal ?? new AbortController().signal;
        requests.push({ url: String(url), signal });
        return new Promise((_, reject) => signal.addEventListener("abort", () => reject(new Error("aborted"))));
      }),
    );
    const stops = Array.from({ length: 65 }, (_, windowId) => watchWindowFrames(windowId, () => true));
    // Each watch restarts the requests; only the last ones stay open.
    const open = () => requests.filter(({ signal }) => !signal.aborted);
    await vi.waitFor(() => expect(open()).toHaveLength(2));
    const named = open().map(({ url }) => (new URL(url, "http://x").searchParams.get("have") ?? "").split(",").length);
    for (const stop of stops) stop();
    expect(named).toEqual([64, 1]);
  });

  it("streams the desktop's frames from the engine's loopback port when it has one", async () => {
    vi.stubGlobal("__TAURI_INTERNALS__", { convertFileSrc: () => "http://spwin.localhost/" });
    vi.stubGlobal("__SUPERPOSITION_FRAME_STREAM__", "http://127.0.0.1:4100/window/stream?token=ab");
    const urls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof fetch>((url, init) => {
        urls.push(String(url));
        return new Promise((_, reject) => init?.signal?.addEventListener("abort", () => reject(new Error("aborted"))));
      }),
    );
    const stop = watchWindowFrames(9, () => true);
    await vi.waitFor(() => expect(urls).toHaveLength(1));
    stop();
    expect(urls).toEqual(["http://127.0.0.1:4100/window/stream?token=ab&have=9.0"]);
  });

  it("asks the desktop scheme one waiting request at a time, from the drawn version", async () => {
    vi.stubGlobal("__TAURI_INTERNALS__", { convertFileSrc: () => "http://spwin.localhost/" });
    const urls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof fetch>((url, init) => {
        urls.push(String(url));
        if (urls.length === 1) return Promise.resolve(new Response(new Uint8Array(frameBytes(9, 7, [0, 255, 0, 255]))));
        // Later requests wait until aborted, as the engine holds them.
        return new Promise((_, reject) => init?.signal?.addEventListener("abort", () => reject(new Error("aborted"))));
      }),
    );
    const stop = watchWindowFrames(9, () => true);
    await vi.waitFor(() => expect(urls).toHaveLength(2));
    stop();
    expect(urls).toEqual([
      "http://spwin.localhost/window/frames?have=9.0",
      "http://spwin.localhost/window/frames?have=9.7",
    ]);
  });

  it("sends input in order and collapses motion queued behind a call", async () => {
    const sent: WindowInputEvent[] = [];
    let release = () => {};
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof fetch>(async (_url, init) => {
        const call = JSON.parse(String(init?.body)) as { params: { event: WindowInputEvent } };
        sent.push(call.params.event);
        // Hold the first call so the rest queue behind it.
        if (sent.length === 1) await new Promise<void>((resolve) => (release = resolve));
        return Response.json(null);
      }),
    );

    const send = windowInputSender(3);
    send({ type: "pointerDown", x: 1, y: 1, button: "left" });
    send({ type: "pointerMove", x: 2, y: 2 });
    send({ type: "pointerMove", x: 3, y: 3 });
    send({ type: "wheel", x: 3, y: 3, dx: 0, dy: 10 });
    send({ type: "wheel", x: 3, y: 3, dx: 0, dy: 15 });
    send({ type: "pointerUp", x: 3, y: 3, button: "left" });
    release();
    await vi.waitFor(() => expect(sent).toHaveLength(4));

    expect(sent).toEqual([
      { type: "pointerDown", x: 1, y: 1, button: "left" },
      { type: "pointerMove", x: 3, y: 3 },
      { type: "wheel", x: 3, y: 3, dx: 0, dy: 25 },
      { type: "pointerUp", x: 3, y: 3, button: "left" },
    ]);
  });
});
