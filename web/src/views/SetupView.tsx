import { Button, SegmentedControl, SegmentedControlItem, StateDot } from "@/components/ui/primitives";
import { spStore, useSpState } from "@/engine/store";
import type { SetupTab } from "@/engine/types";

export function SetupView() {
  const setupTab = useSpState((s) => s.setupTab);
  const deviceName = useSpState((s) => s.deviceName);
  const sampleRateHz = useSpState((s) => s.sampleRateHz);
  const bufferFrames = useSpState((s) => s.bufferFrames);
  const catalog = useSpState((s) => s.catalog);
  const racks = useSpState((s) => s.racks);

  return (
    <div data-testid="sp-setup" className="flex-1 min-h-0 px-3 pt-2 flex flex-col gap-3 overflow-hidden">
      <div className="flex items-center justify-between shrink-0">
        <SegmentedControl
          aria-label="Setup sections"
          value={setupTab}
          onValueChange={(v) => spStore.setSetupTab(v as SetupTab)}
        >
          <SegmentedControlItem value="audio">Audio</SegmentedControlItem>
          <SegmentedControlItem value="midi">MIDI</SegmentedControlItem>
          <SegmentedControlItem value="plugins">Plug-ins</SegmentedControlItem>
          <SegmentedControlItem value="diagnostics">Diagnostics</SegmentedControlItem>
        </SegmentedControl>
        <Button size="md" variant="outline" onClick={() => spStore.setScreen("overview")}>
          Done
        </Button>
      </div>

      <div className="flex-1 min-h-0 overflow-y-auto">
        {setupTab === "audio" && (
          <div className="max-w-[540px] rounded-[10px] border border-hairline bg-surface p-4 flex flex-col gap-3">
            <h2 className="text-[13px] font-semibold text-ink">Audio Device & Tunnel</h2>
            <div className="grid grid-cols-2 gap-2 font-mono text-[11px]">
              <div className="p-2.5 rounded-[6px] bg-base border border-hairline">
                <div className="text-ink-dim">Endpoint</div>
                <div className="text-ink mt-0.5">{deviceName}</div>
              </div>
              <div className="p-2.5 rounded-[6px] bg-base border border-hairline">
                <div className="text-ink-dim">Format</div>
                <div className="text-ink mt-0.5">{sampleRateHz} Hz · {bufferFrames} frames</div>
              </div>
            </div>
          </div>
        )}

        {setupTab === "plugins" && (
          <div className="max-w-[760px] rounded-[10px] border border-hairline bg-surface p-4 flex flex-col gap-2">
            <div className="flex items-center justify-between">
              <h2 className="text-[13px] font-semibold text-ink">Scanned VST3 Plug-ins ({catalog.length})</h2>
              <Button size="sm" variant="primary" onClick={() => spStore.rescanPlugins()}>
                Rescan bundles
              </Button>
            </div>
            <div className="flex flex-col gap-1">
              {catalog.map((c) => (
                <div
                  key={c.id}
                  className="h-8 px-2.5 rounded-[6px] border border-hairline bg-base flex items-center justify-between text-[12px]"
                >
                  <span className="font-medium text-ink">{c.name}</span>
                  <span className="text-ink-dim">{c.vendor}</span>
                  <span className="font-mono text-[11px] text-ink-dim">{c.platform}</span>
                  <StateDot state="ready" />
                </div>
              ))}
            </div>
          </div>
        )}

        {setupTab === "diagnostics" && (
          <div className="max-w-[760px] rounded-[10px] border border-hairline bg-surface p-4 flex flex-col gap-2">
            <h2 className="text-[13px] font-semibold text-ink">Worker Diagnostics & Latency</h2>
            <div className="flex flex-col gap-1">
              {racks.map((r) => (
                <div
                  key={r.id}
                  className="h-7 px-2.5 rounded-[6px] border border-hairline bg-base flex items-center justify-between font-mono text-[11px]"
                >
                  <span className="text-ink">{String(r.index).padStart(2, "0")} {r.name}</span>
                  <span className="text-ink-dim">{r.pipelined ? "Pipelined (+1 block)" : "Same-block"}</span>
                  <StateDot state="ready" />
                </div>
              ))}
            </div>
          </div>
        )}

        {setupTab === "midi" && (
          <div className="max-w-[540px] rounded-[10px] border border-hairline bg-surface p-4 text-[12px] text-ink-dim">
            MIDI CC learn & controller bindings map directly to rack gain, mute, bypass, and normalized plug-in parameters.
          </div>
        )}
      </div>
    </div>
  );
}
