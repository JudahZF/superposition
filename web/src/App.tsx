import * as React from "react";
import { SpOverlays } from "@/components/Overlays";
import { FaultBanner, SceneBar, TopBar } from "@/components/TopBarAndSceneBar";
import { spStore, useSpState } from "@/engine/store";
import { OverviewView } from "@/views/OverviewView";
import { RackView } from "@/views/RackView";
import { SetupView } from "@/views/SetupView";

export function App() {
  const screen = useSpState((s) => s.screen);

  // Hash navigation for screenshots & deep links (#overview, #rack, #setup)
  React.useEffect(() => {
    const applyHash = () => {
      const h = window.location.hash.replace("#", "");
      if (h === "overview" || h === "rack" || h === "setup") {
        spStore.setScreen(h);
      }
    };
    applyHash();
    window.addEventListener("hashchange", applyHash);
    return () => window.removeEventListener("hashchange", applyHash);
  }, []);

  // Keyboard shortcuts (Esc hierarchy, Cmd/Ctrl+S save, Cmd/Ctrl+0..9 pages)
  React.useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        spStore.closeTopmost();
        return;
      }
      if (e.repeat) return;
      const target = e.target as HTMLElement | null;
      const onInteractive = Boolean(
        target?.closest?.('button, [role="button"], input, textarea, select, [contenteditable="true"]')
      );
      if (
        e.key === "Enter" &&
        !e.metaKey &&
        !e.ctrlKey &&
        !e.altKey &&
        !onInteractive
      ) {
        const cur = spStore.getState();
        if (cur.screen === "rack" && cur.overlay.kind === "none") {
          e.preventDefault();
          spStore.toggleSlotEditor(cur.selectedRackId, cur.selectedSlotIndex);
          return;
        }
      }
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
        e.preventDefault();
        spStore.saveSession();
      } else if ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === "c") {
        e.preventDefault();
        spStore.captureScene();
      } else if ((e.metaKey || e.ctrlKey) && e.key === "0") {
        e.preventDefault();
        spStore.setActivePage(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  return (
    <div className="h-screen w-screen overflow-hidden flex flex-col bg-base text-ink">
      <TopBar />
      <FaultBanner />
      <main className="flex-1 min-h-0 flex flex-col overflow-hidden">
        {screen === "overview" && <OverviewView />}
        {screen === "rack" && <RackView />}
        {screen === "setup" && <SetupView />}
      </main>
      <SceneBar />
      <SpOverlays />
    </div>
  );
}
