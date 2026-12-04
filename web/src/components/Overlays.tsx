import * as React from "react";
import { Trash2, X } from "lucide-react";
import { Button } from "@/components/ui/primitives";
import type {
  ParameterChoice,
  PhysicalChannels,
  RackView,
  SceneParameterRef,
  SceneParameterTransition,
  SceneScope,
  SidechainSource,
  SlotView,
  Snapshot,
} from "@/engine/hostApi";
import { useSpState, useSpStore } from "@/engine/store";
import { cn } from "@/lib/utils";

const MAX_CHANNELS = 64;

function selectedDeviceChannels(snapshot: Snapshot, kind: "input" | "output"): number {
  if (kind === "input") {
    const dev = snapshot.audio.inputs.find((d) => d.id === snapshot.audio.selectedInputId);
    return dev ? Math.min(MAX_CHANNELS, dev.channels) : 0;
  }
  const dev = snapshot.audio.outputs.find((d) => d.id === snapshot.audio.selectedOutputId);
  return dev ? Math.min(MAX_CHANNELS, dev.channels) : 0;
}

function channelFits(ch: PhysicalChannels | null, count: number): boolean {
  if (!ch) return true;
  if (ch.kind === "mono") return ch.channel < count;
  return ch.left !== ch.right && ch.left < count && ch.right < count;
}

function PluginPickerOverlay({ rackId, onClose }: { rackId: string; onClose: () => void }) {
  const store = useSpStore();
  const catalog = useSpState((s) => s.snapshot?.plugins.catalog ?? []);
  const rack = useSpState((s) => s.snapshot?.racks.find((r) => r.id === rackId) ?? null);
  const [query, setQuery] = React.useState("");
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);

  const filtered = catalog.filter((p) =>
    `${p.name} ${p.vendor} ${p.platform}`.toLowerCase().includes(query.toLowerCase())
  );

  const pick = async (buildId: string) => {
    setBusy(true);
    setError(null);
    const res = await store.addPluginToRack(rackId, buildId);
    setBusy(false);
    if (!res.ok) {
      setError(res.error ?? "Could not add plug-in");
    }
  };

  return (
    <div
      data-testid="overlay-plugin-picker"
      className="w-[440px] max-h-[75vh] rounded-[10px] border border-hairline bg-surface p-4 shadow-2xl flex flex-col gap-3"
    >
      <div className="flex items-center justify-between">
        <h2 className="text-[13px] font-semibold text-ink">
          Add plug-in{rack ? ` · ${rack.name}` : ""}
        </h2>
        <Button size="icon" variant="ghost" onClick={onClose} aria-label="Close">
          <X className="w-4 h-4" />
        </Button>
      </div>
      <input
        type="text"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="Filter scanned VST3 plug-ins…"
        autoFocus
        className="h-8 rounded-[6px] border border-hairline bg-base px-2.5 text-[12px] text-ink placeholder:text-ink-dim"
      />
      {error && (
        <div role="alert" className="px-2.5 py-1.5 rounded-[6px] border border-fault bg-fault-tint text-[11px] text-fault">
          {error}
        </div>
      )}
      <div className="flex-1 overflow-y-auto flex flex-col gap-1 min-h-[120px]">
        {catalog.length === 0 ? (
          <div className="py-6 flex flex-col items-center gap-2 text-center text-[12px] text-ink-dim">
            <span>No scanned VST3 plug-ins in the catalog.</span>
            <Button
              size="sm"
              variant="outline"
              onClick={() => {
                onClose();
                store.setSetupTab("plugins");
                store.setScreen("setup");
              }}
            >
              Open Setup → Plug-ins
            </Button>
          </div>
        ) : filtered.length === 0 ? (
          <div className="py-6 text-center text-[12px] text-ink-dim">No matching plug-ins.</div>
        ) : (
          filtered.map((p) => (
            <button
              key={p.buildId}
              type="button"
              disabled={busy}
              onClick={() => void pick(p.buildId)}
              className="min-h-8 py-1 px-2.5 rounded-[6px] border border-hairline bg-base hover:bg-hover-fill disabled:opacity-50 flex items-center justify-between gap-2 text-left cursor-pointer"
            >
              <div className="min-w-0">
                <div className="text-[12px] font-medium text-ink truncate">{p.name}</div>
                <div className="text-[10px] text-ink-dim truncate">
                  {p.vendor} · v{p.version}
                </div>
              </div>
              <div className="flex items-center gap-1.5 shrink-0">
                {p.sidechainCapable && (
                  <span className="px-1 rounded-[3px] bg-info-tint border border-info/50 font-mono text-[9px] text-info">
                    SC
                  </span>
                )}
                <span className="font-mono text-[10px] text-ink-dim">
                  {p.platform === "windows" ? "Wine" : "Native"}
                </span>
              </div>
            </button>
          ))
        )}
      </div>
    </div>
  );
}

function RouteOverlay({
  rack,
  snapshot,
  onClose,
}: {
  rack: RackView;
  snapshot: Snapshot;
  onClose: () => void;
}) {
  const store = useSpStore();
  const inChCount = selectedDeviceChannels(snapshot, "input");
  const outChCount = selectedDeviceChannels(snapshot, "output");

  const [inMode, setInMode] = React.useState<"none" | "mono" | "stereo">(
    rack.route.input === null ? "none" : rack.route.input.kind
  );
  const [inMono, setInMono] = React.useState<number>(
    rack.route.input?.kind === "mono" ? rack.route.input.channel : 0
  );
  const [inLeft, setInLeft] = React.useState<number>(
    rack.route.input?.kind === "stereo" ? rack.route.input.left : 0
  );
  const [inRight, setInRight] = React.useState<number>(
    rack.route.input?.kind === "stereo" ? rack.route.input.right : 1
  );

  const [outMode, setOutMode] = React.useState<"mono" | "stereo">(rack.route.output.kind);
  const [outMono, setOutMono] = React.useState<number>(
    rack.route.output.kind === "mono" ? rack.route.output.channel : 0
  );
  const [outLeft, setOutLeft] = React.useState<number>(
    rack.route.output.kind === "stereo" ? rack.route.output.left : 0
  );
  const [outRight, setOutRight] = React.useState<number>(
    rack.route.output.kind === "stereo" ? rack.route.output.right : 1
  );

  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);

  const inputRoute: PhysicalChannels | null =
    inMode === "none"
      ? null
      : inMode === "mono"
        ? { kind: "mono", channel: inMono }
        : { kind: "stereo", left: inLeft, right: inRight };

  const outputRoute: PhysicalChannels =
    outMode === "mono"
      ? { kind: "mono", channel: outMono }
      : { kind: "stereo", left: outLeft, right: outRight };

  const inOptionsCount = Math.max(inChCount, inMono + 1, inLeft + 1, inRight + 1, 8);
  const outOptionsCount = Math.max(outChCount, outMono + 1, outLeft + 1, outRight + 1, 8);

  const sameStereoError =
    (inMode === "stereo" && inLeft === inRight) || (outMode === "stereo" && outLeft === outRight);
  const outOfDeviceBounds =
    (inChCount > 0 && !channelFits(inputRoute, inChCount)) ||
    (outChCount > 0 && !channelFits(outputRoute, outChCount));

  const apply = async () => {
    if (sameStereoError) {
      setError("Left and right stereo channels must be different.");
      return;
    }
    setBusy(true);
    setError(null);
    const res = await store.setRackRoute(rack.id, { input: inputRoute, output: outputRoute });
    setBusy(false);
    if (res.ok) {
      onClose();
    } else {
      setError(res.error ?? "Failed to update route");
    }
  };

  return (
    <div
      data-testid="overlay-route"
      className="w-[400px] rounded-[10px] border border-hairline bg-surface p-4 shadow-2xl flex flex-col gap-3"
    >
      <div className="flex items-center justify-between">
        <h2 className="text-[13px] font-semibold text-ink">Routing · {rack.name}</h2>
        <Button size="icon" variant="ghost" onClick={onClose} aria-label="Close">
          <X className="w-4 h-4" />
        </Button>
      </div>

      {/* Input section */}
      <div className="flex flex-col gap-1.5 rounded-[8px] border border-hairline bg-base p-3">
        <div className="flex items-center justify-between">
          <span className="text-[12px] font-medium text-ink">Input</span>
          <span className="font-mono text-[10px] text-ink-dim">
            {inChCount > 0 ? `${inChCount} device ch` : "No input device"}
          </span>
        </div>
        <div className="grid grid-cols-3 gap-1">
          {(["none", "mono", "stereo"] as const).map((m) => (
            <button
              key={m}
              type="button"
              onClick={() => setInMode(m)}
              className={cn(
                "h-7 rounded-[5px] border text-[11px] font-medium cursor-pointer",
                inMode === m
                  ? "bg-accent border-accent text-accent-ink"
                  : "bg-surface border-hairline text-ink-dim hover:text-ink"
              )}
            >
              {m === "none" ? "No input" : m === "mono" ? "Mono" : "Stereo"}
            </button>
          ))}
        </div>
        {inMode === "mono" && (
          <label className="flex items-center justify-between gap-2 text-[11px] text-ink-dim mt-1">
            <span>Channel</span>
            <select
              aria-label="Input mono channel"
              value={inMono}
              onChange={(e) => setInMono(Number(e.target.value))}
              className="h-7 rounded-[5px] border border-hairline bg-surface px-2 font-mono text-[11px] text-ink"
            >
              {Array.from({ length: Math.min(MAX_CHANNELS, inOptionsCount) }, (_, i) => (
                <option key={i} value={i}>
                  In {i + 1}
                  {inChCount > 0 && i >= inChCount ? " (unavailable)" : ""}
                </option>
              ))}
            </select>
          </label>
        )}
        {inMode === "stereo" && (
          <div className="grid grid-cols-2 gap-2 mt-1">
            <label className="flex flex-col gap-1 text-[11px] text-ink-dim">
              <span>Left</span>
              <select
                aria-label="Input left channel"
                value={inLeft}
                onChange={(e) => {
                  const left = Number(e.target.value);
                  setInLeft(left);
                  if (left === inRight) {
                    setInRight(left + 1 < MAX_CHANNELS ? left + 1 : Math.max(0, left - 1));
                  }
                }}
                className="h-7 rounded-[5px] border border-hairline bg-surface px-2 font-mono text-[11px] text-ink"
              >
                {Array.from({ length: Math.min(MAX_CHANNELS, inOptionsCount) }, (_, i) => (
                  <option key={i} value={i}>
                    In {i + 1}
                  </option>
                ))}
              </select>
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-ink-dim">
              <span>Right</span>
              <select
                aria-label="Input right channel"
                value={inRight}
                onChange={(e) => setInRight(Number(e.target.value))}
                className="h-7 rounded-[5px] border border-hairline bg-surface px-2 font-mono text-[11px] text-ink"
              >
                {Array.from({ length: Math.min(MAX_CHANNELS, inOptionsCount) }, (_, i) => (
                  <option key={i} value={i}>
                    In {i + 1}
                  </option>
                ))}
              </select>
            </label>
          </div>
        )}
      </div>

      {/* Output section */}
      <div className="flex flex-col gap-1.5 rounded-[8px] border border-hairline bg-base p-3">
        <div className="flex items-center justify-between">
          <span className="text-[12px] font-medium text-ink">Output</span>
          <span className="font-mono text-[10px] text-ink-dim">
            {outChCount > 0 ? `${outChCount} device ch` : "No output device"}
          </span>
        </div>
        <div className="grid grid-cols-2 gap-1">
          {(["mono", "stereo"] as const).map((m) => (
            <button
              key={m}
              type="button"
              onClick={() => setOutMode(m)}
              className={cn(
                "h-7 rounded-[5px] border text-[11px] font-medium cursor-pointer",
                outMode === m
                  ? "bg-accent border-accent text-accent-ink"
                  : "bg-surface border-hairline text-ink-dim hover:text-ink"
              )}
            >
              {m === "mono" ? "Mono" : "Stereo"}
            </button>
          ))}
        </div>
        {outMode === "mono" && (
          <label className="flex items-center justify-between gap-2 text-[11px] text-ink-dim mt-1">
            <span>Channel</span>
            <select
              aria-label="Output mono channel"
              value={outMono}
              onChange={(e) => setOutMono(Number(e.target.value))}
              className="h-7 rounded-[5px] border border-hairline bg-surface px-2 font-mono text-[11px] text-ink"
            >
              {Array.from({ length: Math.min(MAX_CHANNELS, outOptionsCount) }, (_, i) => (
                <option key={i} value={i}>
                  Out {i + 1}
                  {outChCount > 0 && i >= outChCount ? " (unavailable)" : ""}
                </option>
              ))}
            </select>
          </label>
        )}
        {outMode === "stereo" && (
          <div className="grid grid-cols-2 gap-2 mt-1">
            <label className="flex flex-col gap-1 text-[11px] text-ink-dim">
              <span>Left</span>
              <select
                aria-label="Output left channel"
                value={outLeft}
                onChange={(e) => {
                  const left = Number(e.target.value);
                  setOutLeft(left);
                  if (left === outRight) {
                    setOutRight(left + 1 < MAX_CHANNELS ? left + 1 : Math.max(0, left - 1));
                  }
                }}
                className="h-7 rounded-[5px] border border-hairline bg-surface px-2 font-mono text-[11px] text-ink"
              >
                {Array.from({ length: Math.min(MAX_CHANNELS, outOptionsCount) }, (_, i) => (
                  <option key={i} value={i}>
                    Out {i + 1}
                  </option>
                ))}
              </select>
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-ink-dim">
              <span>Right</span>
              <select
                aria-label="Output right channel"
                value={outRight}
                onChange={(e) => setOutRight(Number(e.target.value))}
                className="h-7 rounded-[5px] border border-hairline bg-surface px-2 font-mono text-[11px] text-ink"
              >
                {Array.from({ length: Math.min(MAX_CHANNELS, outOptionsCount) }, (_, i) => (
                  <option key={i} value={i}>
                    Out {i + 1}
                  </option>
                ))}
              </select>
            </label>
          </div>
        )}
      </div>

      {outOfDeviceBounds && (
        <div className="px-2.5 py-1.5 rounded-[6px] border border-warn bg-warn-tint text-[11px] text-warn">
          Selected channel exceeds the currently connected device channels.
        </div>
      )}

      {error && (
        <div role="alert" className="px-2.5 py-1.5 rounded-[6px] border border-fault bg-fault-tint text-[11px] text-fault">
          {error}
        </div>
      )}

      <div className="flex items-center justify-end gap-2">
        <Button size="md" variant="outline" disabled={busy} onClick={onClose}>
          Cancel
        </Button>
        <Button size="md" variant="primary" disabled={busy} onClick={() => void apply()}>
          {busy ? "Applying…" : "Apply"}
        </Button>
      </div>
    </div>
  );
}

function SidechainOverlay({
  rack,
  slot,
  snapshot,
  onClose,
}: {
  rack: RackView;
  slot: SlotView;
  snapshot: Snapshot;
  onClose: () => void;
}) {
  const store = useSpStore();
  const inChCount = selectedDeviceChannels(snapshot, "input");
  const otherRacks = snapshot.racks.filter((r) => r.id !== rack.id);

  const initialKind: "none" | "input" | "rack" =
    slot.sidechain === null ? "none" : slot.sidechain.kind;

  const [kind, setKind] = React.useState<"none" | "input" | "rack">(initialKind);
  const [inLeft, setInLeft] = React.useState<number>(
    slot.sidechain?.kind === "input" ? slot.sidechain.left : 0
  );
  const [inRight, setInRight] = React.useState<number>(
    slot.sidechain?.kind === "input" ? slot.sidechain.right : 1
  );
  const [sourceRackId, setSourceRackId] = React.useState<string>(
    slot.sidechain?.kind === "rack" ? slot.sidechain.rackId : otherRacks[0]?.id ?? ""
  );
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);

  const pairCount = Math.max(Math.floor(inChCount / 2), Math.ceil(Math.max(inLeft, inRight, 7) / 2), 4);
  const channelOptions = Math.min(MAX_CHANNELS, Math.max(inChCount, pairCount * 2));

  const apply = async () => {
    let source: SidechainSource | null = null;
    if (kind === "input") {
      if (inLeft === inRight) {
        setError("Left and right sidechain input channels must be different.");
        return;
      }
      source = { kind: "input", left: inLeft, right: inRight };
    } else if (kind === "rack") {
      if (!sourceRackId) {
        setError("Choose a source rack.");
        return;
      }
      source = { kind: "rack", rackId: sourceRackId };
    }

    setBusy(true);
    setError(null);
    const res = await store.setSlotSidechain(rack.id, slot.id, source);
    setBusy(false);
    if (res.ok) {
      onClose();
    } else {
      setError(res.error ?? "Failed to update sidechain");
    }
  };

  return (
    <div
      data-testid="overlay-sidechain"
      className="w-[400px] rounded-[10px] border border-hairline bg-surface p-4 shadow-2xl flex flex-col gap-3"
    >
      <div className="flex items-center justify-between">
        <div className="min-w-0">
          <h2 className="text-[13px] font-semibold text-ink truncate">
            Sidechain · {slot.name}
          </h2>
          <p className="text-[11px] text-ink-dim truncate">
            {rack.name} · Current: {slot.sidechainLabel ?? "None"}
          </p>
        </div>
        <Button size="icon" variant="ghost" onClick={onClose} aria-label="Close">
          <X className="w-4 h-4" />
        </Button>
      </div>

      {!slot.sidechainCapable && (
        <div className="px-2.5 py-1.5 rounded-[6px] border border-warn bg-warn-tint text-[11px] text-warn">
          {slot.name} did not report a stereo sidechain aux input during scanning.
        </div>
      )}

      <div className="grid grid-cols-3 gap-1">
        {(
          [
            { id: "none", label: "None" },
            { id: "input", label: "Physical Input" },
            { id: "rack", label: "Rack Output" },
          ] as const
        ).map((tab) => (
          <button
            key={tab.id}
            type="button"
            disabled={tab.id !== "none" && !slot.sidechainCapable}
            onClick={() => setKind(tab.id)}
            className={cn(
              "h-8 rounded-[6px] border text-[11px] font-medium cursor-pointer disabled:opacity-40 disabled:cursor-default",
              kind === tab.id
                ? "bg-accent border-accent text-accent-ink"
                : "bg-base border-hairline text-ink-dim hover:text-ink"
            )}
          >
            {tab.label}
          </button>
        ))}
      </div>

      {kind === "none" && (
        <p className="text-[12px] text-ink-dim">
          No external sidechain signal will be routed into this plug-in.
        </p>
      )}

      {kind === "input" && (
        <div className="rounded-[8px] border border-hairline bg-base p-3 flex flex-col gap-2">
          <div className="flex items-center justify-between text-[11px] text-ink-dim">
            <span>Stereo physical input pair (same block)</span>
            <span className="font-mono text-[10px]">
              {inChCount > 0 ? `${inChCount} ch` : "No input device"}
            </span>
          </div>
          <label className="flex flex-col gap-1 text-[11px] text-ink-dim">
            <span>Stereo pair preset</span>
            <select
              aria-label="Sidechain physical input pair"
              value={inRight === inLeft + 1 && inLeft % 2 === 0 ? `${inLeft}-${inRight}` : "custom"}
              onChange={(e) => {
                if (e.target.value === "custom") return;
                const [l, r] = e.target.value.split("-").map(Number);
                setInLeft(l);
                setInRight(r);
              }}
              className="h-8 rounded-[5px] border border-hairline bg-surface px-2 font-mono text-[11px] text-ink"
            >
              {Array.from({ length: Math.floor(channelOptions / 2) }, (_, idx) => {
                const l = idx * 2;
                const r = l + 1;
                return (
                  <option key={`${l}-${r}`} value={`${l}-${r}`}>
                    In {l + 1}–{r + 1}
                    {inChCount > 0 && r >= inChCount ? " (unavailable)" : ""}
                  </option>
                );
              })}
              <option value="custom">Custom pair…</option>
            </select>
          </label>
          <div className="grid grid-cols-2 gap-2">
            <label className="flex flex-col gap-1 text-[11px] text-ink-dim">
              <span>Left</span>
              <select
                aria-label="Sidechain left channel"
                value={inLeft}
                onChange={(e) => setInLeft(Number(e.target.value))}
                className="h-7 rounded-[5px] border border-hairline bg-surface px-2 font-mono text-[11px] text-ink"
              >
                {Array.from({ length: channelOptions }, (_, i) => (
                  <option key={i} value={i}>
                    In {i + 1}
                  </option>
                ))}
              </select>
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-ink-dim">
              <span>Right</span>
              <select
                aria-label="Sidechain right channel"
                value={inRight}
                onChange={(e) => setInRight(Number(e.target.value))}
                className="h-7 rounded-[5px] border border-hairline bg-surface px-2 font-mono text-[11px] text-ink"
              >
                {Array.from({ length: channelOptions }, (_, i) => (
                  <option key={i} value={i}>
                    In {i + 1}
                  </option>
                ))}
              </select>
            </label>
          </div>
        </div>
      )}

      {kind === "rack" && (
        <div className="rounded-[8px] border border-hairline bg-base p-3 flex flex-col gap-2">
          <span className="text-[11px] text-ink-dim">
            Another rack&apos;s post-fader output (one block late)
          </span>
          {otherRacks.length === 0 ? (
            <span className="text-[12px] text-ink-dim">No other racks in this session.</span>
          ) : (
            <select
              aria-label="Sidechain source rack"
              value={sourceRackId}
              onChange={(e) => setSourceRackId(e.target.value)}
              className="h-8 rounded-[5px] border border-hairline bg-surface px-2 text-[12px] text-ink"
            >
              {otherRacks.map((r) => {
                const idx = snapshot.racks.findIndex((x) => x.id === r.id) + 1;
                return (
                  <option key={r.id} value={r.id}>
                    {String(idx).padStart(2, "0")} · {r.name}
                  </option>
                );
              })}
            </select>
          )}
        </div>
      )}

      {error && (
        <div role="alert" className="px-2.5 py-1.5 rounded-[6px] border border-fault bg-fault-tint text-[11px] text-fault">
          {error}
        </div>
      )}

      <div className="flex items-center justify-end gap-2">
        <Button size="md" variant="outline" disabled={busy} onClick={onClose}>
          Cancel
        </Button>
        <Button size="md" variant="primary" disabled={busy} onClick={() => void apply()}>
          {busy ? "Applying…" : "Apply"}
        </Button>
      </div>
    </div>
  );
}

function paramKey(p: Pick<ParameterChoice, "rackId" | "slotId" | "parameterId">): string {
  return `${p.rackId}::${p.slotId}::${p.parameterId}`;
}

function SceneEditorOverlay({
  sceneId,
  snapshot,
  onClose,
}: {
  sceneId: string;
  snapshot: Snapshot;
  onClose: () => void;
}) {
  const store = useSpStore();
  const scene = snapshot.scenes.find((s) => s.id === sceneId);

  const [name, setName] = React.useState(scene?.name ?? "");
  const [transitionMs, setTransitionMs] = React.useState<number>(scene?.transitionMs ?? snapshot.fadeMs);
  const [selectedRacks, setSelectedRacks] = React.useState<Set<string>>(
    () => new Set(scene?.rackIds ?? [])
  );
  const [racksDirty, setRacksDirty] = React.useState(false);

  const [paramsLoading, setParamsLoading] = React.useState(true);
  const [paramsError, setParamsError] = React.useState<string | null>(null);
  const [choices, setChoices] = React.useState<ParameterChoice[]>([]);
  const [paramsDirty, setParamsDirty] = React.useState(false);
  const [paramFilter, setParamFilter] = React.useState("");

  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);

  React.useEffect(() => {
    let cancelled = false;
    setParamsLoading(true);
    setParamsError(null);
    void store.getSceneParameters(sceneId).then((res) => {
      if (cancelled) return;
      setParamsLoading(false);
      if (res.ok && res.result) {
        setChoices(res.result);
      } else {
        setParamsError(res.error ?? "Could not load scene parameters");
      }
    });
    return () => {
      cancelled = true;
    };
  }, [store, sceneId]);

  if (!scene) return null;

  const toggleRack = (rackId: string) => {
    setRacksDirty(true);
    setSelectedRacks((prev) => {
      const next = new Set(prev);
      if (next.has(rackId)) next.delete(rackId);
      else next.add(rackId);
      return next;
    });
  };

  const toggleParam = (key: string) => {
    setParamsDirty(true);
    setChoices((prev) =>
      prev.map((c) => (paramKey(c) === key ? { ...c, selected: !c.selected } : c))
    );
  };

  const setParamTransition = (key: string, transition: SceneParameterTransition) => {
    setParamsDirty(true);
    setChoices((prev) =>
      prev.map((c) => (paramKey(c) === key ? { ...c, transition } : c))
    );
  };

  const selectedParamCount = choices.filter((c) => c.selected).length;
  const filteredChoices = choices.filter((c) =>
    `${c.label} ${c.location}`.toLowerCase().includes(paramFilter.toLowerCase())
  );

  const apply = async () => {
    const trimmed = name.trim();
    if (!trimmed) {
      setError("Scene name cannot be empty.");
      return;
    }
    const clampedFade = Math.max(0, Math.min(10000, Math.round(Number(transitionMs) || 0)));
    const scope: SceneScope = {
      name: trimmed,
      transitionMs: clampedFade,
    };
    if (racksDirty) {
      scope.rackIds = snapshot.racks.filter((r) => selectedRacks.has(r.id)).map((r) => r.id);
    }
    if (paramsDirty) {
      scope.parameters = choices
        .filter((c) => c.selected)
        .map<SceneParameterRef>((c) => ({
          rackId: c.rackId,
          slotId: c.slotId,
          parameterId: c.parameterId,
          transition: c.transition,
        }));
    }

    setBusy(true);
    setError(null);
    const res = await store.editScene(scene.id, scope);
    setBusy(false);
    if (res.ok) {
      onClose();
    } else {
      setError(res.error ?? "Failed to save scene");
    }
  };

  return (
    <div
      data-testid="overlay-scene-editor"
      className="w-[540px] max-h-[82vh] rounded-[10px] border border-hairline bg-surface p-4 shadow-2xl flex flex-col gap-3"
    >
      <div className="flex items-center justify-between shrink-0">
        <h2 className="text-[13px] font-semibold text-ink">Edit Scene · {scene.name}</h2>
        <Button size="icon" variant="ghost" onClick={onClose} aria-label="Close">
          <X className="w-4 h-4" />
        </Button>
      </div>

      {/* Name + Fade */}
      <div className="grid grid-cols-[1fr_130px] gap-2 shrink-0">
        <label className="flex flex-col gap-1 text-[11px] text-ink-dim">
          <span>Scene name</span>
          <input
            aria-label="Scene name"
            type="text"
            value={name}
            onChange={(e) => setName(e.target.value)}
            className="h-8 rounded-[6px] border border-hairline bg-base px-2.5 text-[12px] text-ink"
          />
        </label>
        <label className="flex flex-col gap-1 text-[11px] text-ink-dim">
          <span>Fade (ms)</span>
          <input
            aria-label="Scene fade ms"
            type="number"
            min={0}
            max={10000}
            step={50}
            value={transitionMs}
            onChange={(e) => setTransitionMs(Number(e.target.value))}
            className="h-8 rounded-[6px] border border-hairline bg-base px-2.5 font-mono text-[12px] text-ink"
          />
        </label>
      </div>

      {/* Included Racks */}
      <div className="rounded-[8px] border border-hairline bg-base p-2.5 flex flex-col gap-2 shrink-0">
        <div className="flex items-center justify-between">
          <span className="text-[11px] font-semibold text-ink">
            Included racks ({selectedRacks.size}/{snapshot.racks.length})
          </span>
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => {
                setRacksDirty(true);
                setSelectedRacks(new Set(snapshot.racks.map((r) => r.id)));
              }}
              className="text-[10px] text-ink-dim hover:text-ink cursor-pointer"
            >
              All
            </button>
            <span className="text-hairline">·</span>
            <button
              type="button"
              onClick={() => {
                setRacksDirty(true);
                setSelectedRacks(new Set());
              }}
              className="text-[10px] text-ink-dim hover:text-ink cursor-pointer"
            >
              None
            </button>
          </div>
        </div>
        {snapshot.racks.length === 0 ? (
          <span className="text-[11px] text-ink-dim">No racks in session.</span>
        ) : (
          <div className="flex flex-wrap gap-1.5 max-h-[84px] overflow-y-auto">
            {snapshot.racks.map((r, i) => {
              const checked = selectedRacks.has(r.id);
              return (
                <label
                  key={r.id}
                  className={cn(
                    "h-6 px-2 rounded-[5px] border text-[11px] flex items-center gap-1.5 cursor-pointer select-none",
                    checked
                      ? "bg-info-tint border-info text-ink"
                      : "bg-surface border-hairline text-ink-dim hover:text-ink"
                  )}
                >
                  <input
                    type="checkbox"
                    checked={checked}
                    onChange={() => toggleRack(r.id)}
                    className="accent-accent"
                  />
                  <span className="font-mono text-[10px] opacity-75">
                    {String(i + 1).padStart(2, "0")}
                  </span>
                  <span className="truncate max-w-[110px]">{r.name}</span>
                </label>
              );
            })}
          </div>
        )}
      </div>

      {/* Parameter Recall Scope */}
      <div className="flex-1 min-h-[140px] rounded-[8px] border border-hairline bg-base p-2.5 flex flex-col gap-2 overflow-hidden">
        <div className="flex items-center justify-between gap-2 shrink-0">
          <span className="text-[11px] font-semibold text-ink">
            Parameter recall scope ({selectedParamCount} selected)
          </span>
          <input
            type="text"
            value={paramFilter}
            onChange={(e) => setParamFilter(e.target.value)}
            placeholder="Filter parameters…"
            className="h-6 w-[180px] rounded-[5px] border border-hairline bg-surface px-2 text-[11px] text-ink placeholder:text-ink-dim"
          />
        </div>

        <div className="flex-1 min-h-0 overflow-y-auto flex flex-col gap-1">
          {paramsLoading ? (
            <span className="text-[11px] text-ink-dim py-3 text-center">Loading parameters…</span>
          ) : paramsError ? (
            <span className="text-[11px] text-fault py-2">{paramsError}</span>
          ) : filteredChoices.length === 0 ? (
            <span className="text-[11px] text-ink-dim py-3 text-center">
              {choices.length === 0
                ? "No automatable plug-in parameters available in this session."
                : "No parameters match your filter."}
            </span>
          ) : (
            filteredChoices.map((c) => {
              const key = paramKey(c);
              return (
                <div
                  key={key}
                  className="min-h-7 px-2 py-1 rounded-[5px] border border-hairline bg-surface flex items-center justify-between gap-2"
                >
                  <label className="flex items-center gap-2 min-w-0 flex-1 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={c.selected}
                      onChange={() => toggleParam(key)}
                      className="accent-accent shrink-0"
                    />
                    <div className="min-w-0">
                      <div className="text-[11px] font-medium text-ink truncate">{c.label}</div>
                      <div className="text-[10px] text-ink-dim truncate">{c.location}</div>
                    </div>
                  </label>
                  <span className="font-mono text-[10px] text-ink-dim tabular-nums shrink-0">
                    {c.value.toFixed(2)}
                  </span>
                  <select
                    aria-label={`Transition for ${c.label}`}
                    disabled={!c.selected}
                    value={c.transition}
                    onChange={(e) =>
                      setParamTransition(key, e.target.value as SceneParameterTransition)
                    }
                    className="h-6 rounded-[4px] border border-hairline bg-base px-1.5 font-mono text-[10px] text-ink disabled:opacity-40"
                  >
                    <option value="ramp">Ramp</option>
                    <option value="step">Step</option>
                  </select>
                </div>
              );
            })
          )}
        </div>
      </div>

      {error && (
        <div role="alert" className="px-2.5 py-1.5 rounded-[6px] border border-fault bg-fault-tint text-[11px] text-fault shrink-0">
          {error}
        </div>
      )}

      <div className="flex items-center justify-end gap-2 shrink-0">
        <Button size="md" variant="outline" disabled={busy} onClick={onClose}>
          Cancel
        </Button>
        <Button size="md" variant="primary" disabled={busy} onClick={() => void apply()}>
          {busy ? "Applying…" : "Apply"}
        </Button>
      </div>
    </div>
  );
}

function PageEditorOverlay({
  pageId,
  snapshot,
  onClose,
}: {
  pageId: string;
  snapshot: Snapshot;
  onClose: () => void;
}) {
  const store = useSpStore();
  const page = snapshot.pages.find((p) => p.id === pageId);
  const [name, setName] = React.useState(page?.name ?? "");
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);

  if (!page) return null;

  const saveName = async () => {
    setBusy(true);
    setError(null);
    const res = await store.renamePage(page.id, name);
    setBusy(false);
    if (!res.ok) setError(res.error ?? "Failed to rename page");
  };

  const toggleRack = async (rackId: string, included: boolean) => {
    setError(null);
    const res = await store.setPageRack(page.id, rackId, included);
    if (!res.ok) setError(res.error ?? "Failed to update page racks");
  };

  const remove = async () => {
    setBusy(true);
    const res = await store.removePage(page.id);
    setBusy(false);
    if (res.ok) onClose();
    else setError(res.error ?? "Failed to remove page");
  };

  return (
    <div
      data-testid="overlay-page-editor"
      className="w-[400px] max-h-[75vh] rounded-[10px] border border-hairline bg-surface p-4 shadow-2xl flex flex-col gap-3"
    >
      <div className="flex items-center justify-between">
        <h2 className="text-[13px] font-semibold text-ink">Edit Page · {page.name}</h2>
        <Button size="icon" variant="ghost" onClick={onClose} aria-label="Close">
          <X className="w-4 h-4" />
        </Button>
      </div>

      <div className="flex items-center gap-2">
        <input
          aria-label="Page name"
          type="text"
          value={name}
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") void saveName();
          }}
          className="flex-1 h-8 rounded-[6px] border border-hairline bg-base px-2.5 text-[12px] text-ink"
        />
        <Button size="sm" variant="primary" disabled={busy} onClick={() => void saveName()}>
          Rename
        </Button>
      </div>

      <div className="flex-1 min-h-[100px] overflow-y-auto rounded-[8px] border border-hairline bg-base p-2.5 flex flex-col gap-1.5">
        <span className="text-[11px] font-semibold text-ink-dim">Racks on this page</span>
        {snapshot.racks.length === 0 ? (
          <span className="text-[11px] text-ink-dim">No racks in session.</span>
        ) : (
          snapshot.racks.map((r, i) => {
            const included = page.rackIds.includes(r.id);
            return (
              <label
                key={r.id}
                className="h-7 px-2 rounded-[5px] border border-hairline bg-surface flex items-center justify-between text-[12px] cursor-pointer"
              >
                <span className="flex items-center gap-2 min-w-0">
                  <input
                    type="checkbox"
                    checked={included}
                    onChange={(e) => void toggleRack(r.id, e.target.checked)}
                    className="accent-accent"
                  />
                  <span className="font-mono text-[10px] text-ink-dim">
                    {String(i + 1).padStart(2, "0")}
                  </span>
                  <span className="text-ink truncate">{r.name}</span>
                </span>
                <span className="font-mono text-[10px] text-ink-dim">{r.outputLabel}</span>
              </label>
            );
          })
        )}
      </div>

      {error && (
        <div role="alert" className="px-2.5 py-1.5 rounded-[6px] border border-fault bg-fault-tint text-[11px] text-fault">
          {error}
        </div>
      )}

      <div className="flex items-center justify-between">
        <Button size="sm" variant="fault" disabled={busy} onClick={() => void remove()}>
          <Trash2 className="w-3 h-3" />
          <span>Delete page</span>
        </Button>
        <Button size="md" variant="outline" onClick={onClose}>
          Done
        </Button>
      </div>
    </div>
  );
}

export function SpOverlays() {
  const store = useSpStore();
  const overlay = useSpState((s) => s.overlay);
  const snapshot = useSpState((s) => s.snapshot);

  if (overlay.kind === "none" || !snapshot) return null;
  const close = () => store.setOverlay({ kind: "none" });

  let content: React.ReactNode = null;
  if (overlay.kind === "plugin-picker") {
    content = <PluginPickerOverlay rackId={overlay.rackId} onClose={close} />;
  } else if (overlay.kind === "route") {
    const rack = snapshot.racks.find((r) => r.id === overlay.rackId);
    if (rack) content = <RouteOverlay rack={rack} snapshot={snapshot} onClose={close} />;
  } else if (overlay.kind === "sidechain") {
    const rack = snapshot.racks.find((r) => r.id === overlay.rackId);
    const slot = rack?.slots.find((sl) => sl.id === overlay.slotId);
    if (rack && slot) {
      content = <SidechainOverlay rack={rack} slot={slot} snapshot={snapshot} onClose={close} />;
    }
  } else if (overlay.kind === "scene-editor") {
    content = <SceneEditorOverlay sceneId={overlay.sceneId} snapshot={snapshot} onClose={close} />;
  } else if (overlay.kind === "page-editor") {
    content = <PageEditorOverlay pageId={overlay.pageId} snapshot={snapshot} onClose={close} />;
  }

  if (!content) return null;

  return (
    <div
      className="fixed inset-0 z-50 bg-black/60 flex items-center justify-center p-4"
      onClick={(e) => e.target === e.currentTarget && close()}
    >
      {content}
    </div>
  );
}
