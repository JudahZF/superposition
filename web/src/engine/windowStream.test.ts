import { afterEach, describe, expect, it, vi } from "vitest";
import { fetchWindowFrame, windowInputSender, type WindowInputEvent } from "./windowStream";

afterEach(() => vi.unstubAllGlobals());

describe("windowStream", () => {
  it("parses the frame header the engine writes and skips unchanged frames", async () => {
    // Width 2, height 1, version 7 (little-endian), then two RGBA pixels.
    const body = new Uint8Array([2, 0, 0, 0, 1, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 255, 0, 0, 255, 255]);
    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(new Response(body))
      .mockResolvedValueOnce(new Response(null, { status: 204 }));
    vi.stubGlobal("fetch", fetchMock);

    const frame = await fetchWindowFrame(9);
    expect(frame).toMatchObject({ width: 2, height: 1, version: 7 });
    expect([...(frame?.pixels ?? [])]).toEqual([255, 0, 0, 255, 0, 0, 255, 255]);
    expect(await fetchWindowFrame(9, 7)).toBeNull();
    expect(fetchMock.mock.calls.map(([url]) => url)).toEqual([
      "/window/9/frame",
      "/window/9/frame?have=7",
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
