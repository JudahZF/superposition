import * as React from "react";
import { SpOverlays } from "@/components/Overlays";
import { FloatingWindows } from "@/components/StreamedWindows";
import { FaultBanner, RecoveryBanner, SceneBar, TopBar } from "@/components/TopBarAndSceneBar";
import { useSpState, useSpStore } from "@/engine/store";
import { OverviewView } from "@/views/OverviewView";
import { RackView } from "@/views/RackView";
import { SetupView } from "@/views/SetupView";

export function App() {
  const store = useSpStore();
  const screen = useSpState((s) => s.screen);

  // Hash navigation (#overview, #rack, #setup)
  React.useEffect(() => {
    const applyHash = () => {
      const h = window.location.hash.replace("#", "");
      if (h === "overview" || h === "rack" || h === "setup") {
        store.setScreen(h);
      }
    };
    applyHash();
    window.addEventListener("hashchange", applyHash);
    return () => window.removeEventListener("hashchange", applyHash);
  }, [store]);

  // Keyboard shortcuts (Esc hierarchy, Cmd/Ctrl+S save, Cmd/Ctrl+Shift+C capture, Cmd/Ctrl+0..9 pages)
  React.useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        store.closeTopmost();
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
        const cur = store.getState();
        if (cur.screen === "rack" && cur.overlay.kind === "none") {
          e.preventDefault();
          void store.toggleSelectedSlotEditor();
          return;
        }
      }
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
        e.preventDefault();
        void store.saveSession();
      } else if ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === "c") {
        e.preventDefault();
        void store.captureScene();
      } else if ((e.metaKey || e.ctrlKey) && e.key === "0") {
        e.preventDefault();
        store.setActivePage(null);
      } else if ((e.metaKey || e.ctrlKey) && e.key >= "1" && e.key <= "9") {
        const idx = Number(e.key) - 1;
        const page = store.getState().snapshot?.pages[idx];
        if (page) {
          e.preventDefault();
          store.setActivePage(page.id);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [store]);

  return (
    <div className="h-screen w-screen overflow-hidden flex flex-col bg-base text-ink">
      <TopBar />
      <RecoveryBanner />
      <FaultBanner />
      <main className="flex-1 min-h-0 flex flex-col overflow-hidden">
        {screen === "overview" && <OverviewView />}
        {screen === "rack" && <RackView />}
        {screen === "setup" && <SetupView />}
      </main>
      <SceneBar />
      <FloatingWindows />
      <SpOverlays />
    </div>
  );
}
