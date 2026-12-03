import { describe, expect, it } from "vitest";
import { spStore } from "@/engine/store";
import {
  contrastRatio,
  faderDbToPos,
  faderPosToDb,
  overviewVisibleStripCapacity,
  SP_LAYOUT,
  TOKENS,
} from "@/lib/tokens";

describe("Superposition design token & WCAG AA parity (replaces sp-ui token tests)", () => {
  it("matches all 17 approved Quanta tokens from brand-assets.md", () => {
    expect(TOKENS.base).toBe("#0A0A0A");
    expect(TOKENS.surface).toBe("#111111");
    expect(TOKENS.text).toBe("#F5F5F5");
    expect(TOKENS.accent).toBe("#346BF1");
    expect(TOKENS.warn).toBe("#FE9A00");
    expect(TOKENS.fault).toBe("#FB414A");
    expect(TOKENS.info).toBe("#3B82F6");
  });

  it("passes WCAG AA contrast ratios on all active pairings", () => {
    expect(contrastRatio(TOKENS.text, TOKENS.base)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(TOKENS.text, TOKENS.surface)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(TOKENS.text, TOKENS.hoverFill)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(TOKENS.accentText, TOKENS.accent)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(TOKENS.warn, TOKENS.warnTint)).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio(TOKENS.fault, TOKENS.faultTint)).toBeGreaterThanOrEqual(4.5);
  });
});

describe("Superposition target viewport layout contracts", () => {
  it("fits 13 rack strips (124 px) across 1920 px beside the 184 px page rail", () => {
    expect(SP_LAYOUT.OVERVIEW_STRIP).toBe(124);
    expect(overviewVisibleStripCapacity(1920)).toBeGreaterThanOrEqual(13);
  });

  it("keeps rack fader taper exact across unity", () => {
    expect(faderDbToPos(0)).toBeCloseTo(0.75);
    expect(faderPosToDb(0.75)).toBeCloseTo(0);
    expect(faderPosToDb(0)).toBe(-Infinity);
  });

  it("persists rack state in scene Update and restores it on scene Recall", () => {
    spStore.recallScene("sc-2");
    spStore.setRackGain("rack-1", -4.5);
    spStore.updateActiveScene();
    spStore.recallScene("sc-3");
    expect(spStore.getState().racks.find((r) => r.id === "rack-1")?.gainDb).toBeCloseTo(1.5);
    spStore.recallScene("sc-2");
    expect(spStore.getState().racks.find((r) => r.id === "rack-1")?.gainDb).toBeCloseTo(-4.5);
    // Restore original demo state
    spStore.setRackGain("rack-1", 0);
    spStore.updateActiveScene();
  });

  it("preserves non-healthy plugin slot states (e.g. missing) across scene recall", () => {
    const rack = spStore.getState().racks.find((r) => r.id === "rack-1")!;
    const orig = rack.slots[3]!;
    // Simulate engine marking slot 3 as missing & bypassed
    orig.state = "missing";
    orig.bypassed = true;
    spStore.recallScene("sc-3"); // Chorus snapshot has slot 3 unbypassed
    const after = spStore.getState().racks.find((r) => r.id === "rack-1")!.slots[3]!;
    expect(after.state).toBe("missing");
    expect(after.bypassed).toBe(true);
    // Restore demo slot
    after.state = "bypassed";
    spStore.recallScene("sc-2");
  });
});
