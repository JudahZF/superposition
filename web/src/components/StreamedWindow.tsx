import * as React from "react";
import {
  fetchWindowFrame,
  windowInputSender,
  type StreamedPointerButton,
} from "@/engine/windowStream";
import { cn } from "@/lib/utils";

/** DOM `PointerEvent.button` numbers. */
const BUTTONS: readonly StreamedPointerButton[] = ["left", "middle", "right", "back", "forward"];

/** CSS pixels per DOM wheel line and page. */
const LINE_PIXELS = 40;
const PAGE_PIXELS = 400;

/**
 * One streamed window (a plug-in editor, installer or dialog on the engine's private display),
 * drawn on a canvas at its own pixel size and shrunk to fit its container, never enlarged.
 *
 * Pixels are refetched only when `version` moves (from `window.list`). Pointer, wheel and
 * keyboard input go back to the window in its own pixel coordinates; click the canvas to give it
 * the keyboard. Printable keys travel as text unless Ctrl, Alt or Meta is held.
 */
export function StreamedWindow({
  windowId,
  version,
  title,
  className,
}: {
  windowId: number;
  version: number;
  /** Accessible name, such as the window title. */
  title?: string;
  className?: string;
}) {
  const canvasRef = React.useRef<HTMLCanvasElement>(null);
  const wanted = React.useRef(version);
  const send = React.useMemo(() => windowInputSender(windowId), [windowId]);

  const fetchFrames = React.useRef(() => {});

  // Frames: one fetch at a time, repeated until the newest wanted version is drawn. A slow
  // fetch is never aborted by a newer version, so a busy window cannot starve its picture.
  React.useEffect(() => {
    let drawn: number | undefined;
    let fetching = false;
    let alive = true;
    const run = async () => {
      if (fetching) return;
      fetching = true;
      try {
        while (alive && (drawn ?? 0) < wanted.current) {
          const frame = await fetchWindowFrame(windowId, drawn);
          const canvas = canvasRef.current;
          if (!alive || !frame || !canvas) break;
          if (canvas.width !== frame.width) canvas.width = frame.width;
          if (canvas.height !== frame.height) canvas.height = frame.height;
          canvas
            .getContext("2d")
            ?.putImageData(new ImageData(frame.pixels, frame.width, frame.height), 0, 0);
          drawn = frame.version;
        }
      } catch {
        // The next version change retries.
      } finally {
        fetching = false;
      }
    };
    fetchFrames.current = () => void run();
    fetchFrames.current();
    return () => {
      alive = false;
      fetchFrames.current = () => {};
    };
  }, [windowId]);

  React.useEffect(() => {
    wanted.current = version;
    fetchFrames.current();
  }, [version]);

  /** Maps a client position to window pixels through the canvas's CSS scale. */
  const local = React.useCallback((clientX: number, clientY: number) => {
    const canvas = canvasRef.current;
    if (!canvas) return { x: 0, y: 0 };
    const rect = canvas.getBoundingClientRect();
    const scaleX = rect.width > 0 ? canvas.width / rect.width : 1;
    const scaleY = rect.height > 0 ? canvas.height / rect.height : 1;
    return { x: (clientX - rect.left) * scaleX, y: (clientY - rect.top) * scaleY };
  }, []);

  // React's wheel listener is passive; this one must stop the page scrolling.
  React.useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      const unit =
        event.deltaMode === WheelEvent.DOM_DELTA_LINE
          ? LINE_PIXELS
          : event.deltaMode === WheelEvent.DOM_DELTA_PAGE
            ? PAGE_PIXELS
            : 1;
      send({
        type: "wheel",
        ...local(event.clientX, event.clientY),
        dx: event.deltaX * unit,
        dy: event.deltaY * unit,
      });
    };
    canvas.addEventListener("wheel", onWheel, { passive: false });
    return () => canvas.removeEventListener("wheel", onWheel);
  }, [local, send]);

  // Keys sent as key presses, by `code`, so each release matches its press even when the
  // key's value changed in between (Shift released first) and none stays held on blur.
  const held = React.useRef(new Map<string, string>());
  const releaseAll = React.useCallback(() => {
    for (const key of held.current.values()) send({ type: "key", key, down: false });
    held.current.clear();
  }, [send]);
  React.useEffect(() => releaseAll, [releaseAll]);

  const onPointer = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const position = local(event.clientX, event.clientY);
    const button = BUTTONS[event.button];
    switch (event.type) {
      case "pointermove":
        send({ type: "pointerMove", ...position });
        return;
      case "pointerdown":
        if (!button) return;
        event.preventDefault();
        event.currentTarget.focus();
        event.currentTarget.setPointerCapture(event.pointerId);
        send({ type: "pointerDown", ...position, button });
        return;
      case "pointerup":
        if (button) send({ type: "pointerUp", ...position, button });
        return;
    }
  };

  const onKey = (event: React.KeyboardEvent<HTMLCanvasElement>) => {
    event.preventDefault();
    const down = event.type === "keydown";
    const shortcut = event.ctrlKey || event.altKey || event.metaKey;
    if (down && !shortcut && [...event.key].length === 1) {
      send({ type: "text", text: event.key });
      return;
    }
    if (down) {
      held.current.set(event.code, event.key);
      send({ type: "key", key: event.key, down });
      return;
    }
    const key = held.current.get(event.code);
    if (key === undefined) return;
    held.current.delete(event.code);
    send({ type: "key", key, down });
  };

  return (
    <canvas
      ref={canvasRef}
      width={0}
      height={0}
      tabIndex={0}
      role="application"
      aria-label={title || "Streamed window"}
      className={cn("block max-h-full max-w-full touch-none select-none", className)}
      onPointerMove={onPointer}
      onPointerDown={onPointer}
      onPointerUp={onPointer}
      onContextMenu={(event) => event.preventDefault()}
      onKeyDown={onKey}
      onKeyUp={onKey}
      onBlur={releaseAll}
    />
  );
}
