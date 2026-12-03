/**
 * Canonical Quanta / Superposition interface tokens (1:1 parity with sp-ui::design::tokens).
 */
export const TOKENS = {
  base: "#0A0A0A",
  surface: "#111111",
  text: "#F5F5F5",
  dim: "#818181",
  faint: "#4D4D4D",
  hairline: "#232323",
  segmentOff: "#262626",
  hoverFill: "#1A1A1A",
  accent: "#346BF1",
  accentText: "#FFFFFF",
  success: "#10B981",
  warn: "#FE9A00",
  warnTint: "#312108",
  fault: "#FB414A",
  faultTint: "#301214",
  info: "#3B82F6",
  infoTint: "#111C2D",
} as const;

export const SP_LAYOUT = {
  TOP_BAR: 52,
  PAGE_RAIL: 184,
  OVERVIEW_STRIP: 124, // Exactly 13 strips fit across 1920 px (contract ui-design.md §4)
  RACK_INPUT_STRIP: 92,
  RACK_CHAIN: 260,
  RACK_OUTPUT_STRIP: 116,
  RACK_HOT_RAIL: 176,
  SLOT_COUNT: 8,
  MAX_RACKS: 64,
  MAX_PAGES: 16,
  MAX_HOT_PLUGINS: 12,
  METER_FAULT_DB: -3.0,
  CLIP_THRESHOLD_DB: -0.1,
} as const;

export function hexToRgb(hex: string): [number, number, number] {
  const c = hex.replace("#", "");
  return [
    parseInt(c.slice(0, 2), 16),
    parseInt(c.slice(2, 4), 16),
    parseInt(c.slice(4, 6), 16),
  ];
}

function linearSrgb(ch: number): number {
  const s = ch / 255;
  return s <= 0.04045 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
}

export function contrastRatio(hexA: string, hexB: string): number {
  const lum = (hex: string) => {
    const [r, g, b] = hexToRgb(hex);
    return 0.2126 * linearSrgb(r) + 0.7152 * linearSrgb(g) + 0.0722 * linearSrgb(b);
  };
  const a = lum(hexA);
  const b = lum(hexB);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

export function faderDbToPos(db: number): number {
  if (!Number.isFinite(db) || db <= -60) return 0;
  if (db >= 12) return 1;
  if (db >= 0) return 0.75 + (db / 12) * 0.25;
  return ((db + 60) / 60) * 0.75;
}

export function faderPosToDb(pos: number): number {
  const p = Math.max(0, Math.min(1, pos));
  if (p <= 0.004) return -Infinity;
  if (p >= 0.75) return ((p - 0.75) / 0.25) * 12;
  return -60 + (p / 0.75) * 60;
}

export function formatDb(db: number): string {
  if (!Number.isFinite(db) || db <= -60) return "-∞ dB";
  const r = Math.round(db * 10) / 10;
  if (Math.abs(r) < 0.05) return "0.0 dB";
  return `${r > 0 ? "+" : ""}${r.toFixed(1)} dB`;
}

/** Verify how many 124 px strips fit in the overview at a given window width. */
export function overviewVisibleStripCapacity(windowWidth: number): number {
  const outerGutters = 24;
  const railPlusGap = SP_LAYOUT.PAGE_RAIL + 8;
  const available = windowWidth - outerGutters - railPlusGap;
  const gap = 6;
  return Math.floor((available + gap) / (SP_LAYOUT.OVERVIEW_STRIP + gap));
}
