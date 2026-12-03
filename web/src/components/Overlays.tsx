import * as React from "react";
import { X } from "lucide-react";
import { Button } from "@/components/ui/primitives";
import { spStore, useSpState } from "@/engine/store";

export function SpOverlays() {
  const overlay = useSpState((s) => s.overlay);
  const catalog = useSpState((s) => s.catalog);
  const racks = useSpState((s) => s.racks);
  const [query, setQuery] = React.useState("");

  if (overlay.kind === "none") return null;
  const close = () => spStore.setOverlay({ kind: "none" });

  return (
    <div
      className="fixed inset-0 z-50 bg-black/60 flex items-center justify-center"
      onClick={(e) => e.target === e.currentTarget && close()}
    >
      {overlay.kind === "plugin-picker" && (
        <div className="w-[400px] max-h-[70vh] rounded-[10px] border border-hairline bg-surface p-4 shadow-2xl flex flex-col gap-3">
          <div className="flex items-center justify-between">
            <h2 className="text-[13px] font-semibold text-ink">
              Add plug-in · Slot {overlay.slotIndex + 1}
            </h2>
            <Button size="icon" variant="ghost" onClick={close} aria-label="Close">
              <X className="w-4 h-4" />
            </Button>
          </div>
          <input
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Filter VST3 plug-ins…"
            autoFocus
            className="h-8 rounded-[6px] border border-hairline bg-base px-2.5 text-[12px] text-ink placeholder:text-ink-dim"
          />
          <div className="flex-1 overflow-y-auto flex flex-col gap-1">
            {catalog
              .filter((p) => `${p.name} ${p.vendor}`.toLowerCase().includes(query.toLowerCase()))
              .map((p) => (
                <button
                  key={p.id}
                  type="button"
                  onClick={() => spStore.addPluginToSlot(overlay.rackId, overlay.slotIndex, p)}
                  className="h-8 px-2.5 rounded-[6px] border border-hairline bg-base hover:bg-hover-fill flex items-center justify-between text-left cursor-pointer"
                >
                  <span className="text-[12px] font-medium text-ink">{p.name}</span>
                  <span className="font-mono text-[10px] text-ink-dim">
                    {p.vendor} · {p.platform}
                  </span>
                </button>
              ))}
          </div>
        </div>
      )}

      {overlay.kind === "route" && (() => {
        const rack = racks.find((r) => r.id === overlay.rackId);
        if (!rack) return null;
        return (
          <div className="w-[340px] rounded-[10px] border border-hairline bg-surface p-4 shadow-2xl flex flex-col gap-3">
            <div className="flex items-center justify-between">
              <h2 className="text-[13px] font-semibold text-ink">Routing · {rack.name}</h2>
              <Button size="icon" variant="ghost" onClick={close} aria-label="Close">
                <X className="w-4 h-4" />
              </Button>
            </div>
            <div className="text-[12px] text-ink-dim">
              Input: <strong className="font-mono text-ink">{rack.inputLabel}</strong> · Output:{" "}
              <strong className="font-mono text-ink">{rack.outputLabel}</strong>
            </div>
            <Button size="md" variant="primary" onClick={close}>
              Done
            </Button>
          </div>
        );
      })()}

      {(overlay.kind === "sidechain" || overlay.kind === "scene-editor") && (
        <div className="w-[360px] rounded-[10px] border border-hairline bg-surface p-4 shadow-2xl flex flex-col gap-3">
          <div className="flex items-center justify-between">
            <h2 className="text-[13px] font-semibold text-ink">
              {overlay.kind === "sidechain" ? "Sidechain Source" : "Scene Editor"}
            </h2>
            <Button size="icon" variant="ghost" onClick={close} aria-label="Close">
              <X className="w-4 h-4" />
            </Button>
          </div>
          <p className="text-[12px] text-ink-dim">
            {overlay.kind === "sidechain"
              ? "Feed this slot from a physical input pair or another rack's post-fader output."
              : "Edit scene fade time, included racks, and parameter recall scope."}
          </p>
          <Button size="md" variant="primary" onClick={close}>
            Close
          </Button>
        </div>
      )}
    </div>
  );
}
