import * as React from "react";
import { X } from "lucide-react";
import { StreamedWindow } from "@/components/StreamedWindow";
import { Button } from "@/components/ui/primitives";
import { useSpState } from "@/engine/store";
import {
  closeWindow,
  rootWindow,
  useStreamedWindows,
  type StreamedWindowInfo,
} from "@/engine/windowStream";
import { cn } from "@/lib/utils";

/**
 * The streamed editor of the slot shown in the rack view, if it is open. The rack view docks it;
 * every other top-level window floats.
 */
export function useDockedWindow(): StreamedWindowInfo | null {
  const windows = useStreamedWindows();
  const docked = useSpState((s) => {
    if (s.screen !== "rack" || !s.snapshot) return null;
    const rack = s.snapshot.racks.find((r) => r.id === s.selectedRackId) ?? s.snapshot.racks[0];
    const slot = rack?.slots[s.selectedSlotIndex];
    return rack && slot ? `${rack.id}\u0000${slot.id}` : null;
  });
  if (docked === null) return null;
  return (
    windows.find((w) => w.parentId === null && `${w.rackId}\u0000${w.slotId}` === docked) ?? null
  );
}

/**
 * A top-level window at its own pixel size with its popups (menus, drop-downs) placed at their
 * offsets from it, the way the private display lays them out.
 */
export function WindowGroup({ root, className }: { root: StreamedWindowInfo; className?: string }) {
  const windows = useStreamedWindows();
  const popups = windows.filter((w) => w.id !== root.id && rootWindow(w, windows).id === root.id);
  return (
    <div
      className={cn("relative shrink-0", className)}
      style={{ width: root.width, height: root.height }}
    >
      <StreamedWindow
        windowId={root.id}
        version={root.version}
        title={root.title}
        className="max-w-none max-h-none"
      />
      {popups.map((popup) => (
        <div
          key={popup.id}
          className="absolute z-10 shadow-2xl"
          style={{ left: popup.x - root.x, top: popup.y - root.y }}
        >
          <StreamedWindow
            windowId={popup.id}
            version={popup.version}
            title={popup.title}
            className="max-w-none max-h-none"
          />
        </div>
      ))}
    </div>
  );
}

/**
 * Installers, licence managers, dialogs and editors not docked in the rack view, as panels over
 * the app. Drag a panel by its title bar.
 */
export function FloatingWindows() {
  const windows = useStreamedWindows();
  const docked = useDockedWindow();
  const floating = windows.filter((w) => w.parentId === null && w.id !== docked?.id);
  return (
    <>
      {floating.map((w, index) => (
        <FloatingWindow key={w.id} window={w} stackIndex={index} />
      ))}
    </>
  );
}

function FloatingWindow({
  window: w,
  stackIndex,
}: {
  window: StreamedWindowInfo;
  stackIndex: number;
}) {
  const [offset, setOffset] = React.useState({
    x: 80 + stackIndex * 24,
    y: 80 + stackIndex * 24,
  });
  const drag = React.useRef<{
    pointerX: number;
    pointerY: number;
    x: number;
    y: number;
  } | null>(null);

  const onPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || (event.target as HTMLElement).closest("button")) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = {
      pointerX: event.clientX,
      pointerY: event.clientY,
      ...offset,
    };
  };
  const onPointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    const start = drag.current;
    if (!start) return;
    setOffset({
      x: Math.max(0, start.x + event.clientX - start.pointerX),
      y: Math.max(0, start.y + event.clientY - start.pointerY),
    });
  };

  return (
    <div
      role="dialog"
      aria-label={w.title || "Plug-in window"}
      className="fixed z-40 rounded-[8px] border border-hairline bg-surface shadow-2xl overflow-hidden"
      style={{
        left: offset.x,
        top: offset.y,
        maxWidth: "calc(100vw - 16px)",
        maxHeight: "calc(100vh - 16px)",
      }}
    >
      <div
        className="h-8 px-2 flex items-center justify-between gap-2 border-b border-hairline cursor-move select-none touch-none"
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={() => (drag.current = null)}
        onPointerCancel={() => (drag.current = null)}
      >
        <span className="text-[12px] font-medium text-ink truncate">
          {w.title || "Plug-in window"}
        </span>
        <Button
          size="icon"
          variant="ghost"
          aria-label="Close window"
          onClick={() => void closeWindow(w.id).catch(() => undefined)}
        >
          <X className="w-3.5 h-3.5" />
        </Button>
      </div>
      <div className="overflow-auto" style={{ maxHeight: "calc(100vh - 48px)" }}>
        <WindowGroup root={w} />
      </div>
    </div>
  );
}
