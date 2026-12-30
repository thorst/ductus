import { describe, expect, it } from "vitest";
import type { Schemas } from "@/api/client";
import { summary } from "./audit-table";

const entry = (action: string, detail: Record<string, unknown>): Schemas["AuditEntry"] => ({
  id: 1,
  at: "2026-10-29T14:02:00Z",
  action,
  actor: "engine",
  actor_kind: "system",
  outcome: "ok",
  via: "engine",
  detail: detail as Schemas["AuditEntry"]["detail"],
});

describe("summary", () => {
  it("says which version handed over to which, and how long sending paused", () => {
    const detail = {
      from: { version: "0.6.0", pid: 4120, instance: "a" },
      to: { version: "0.6.1", pid: 5233, instance: "b" },
      sending_paused_ms: 180,
    };
    expect(summary(entry("engine.handover", detail))).toBe(
      "v0.6.0 (pid 4120) → v0.6.1 (pid 5233) · sending paused 180 ms",
    );
  });

  it("says what a reload applied, who asked and why", () => {
    const inPlace = {
      applied: "in_place",
      ok: true,
      interfaces: ["adt-in", "lab-out"],
      by: "todd",
      reason: "new codes",
    };
    expect(summary(entry("engine.reload", inPlace))).toBe("in place: adt-in, lab-out · asked by todd: new codes");
    const nothing = { applied: "nothing", ok: true, interfaces: [], by: "systemd (systemctl reload)" };
    expect(summary(entry("engine.reload", nothing))).toBe("nothing to apply · asked by systemd (systemctl reload)");
    const refused = { applied: "refused", ok: false, outcome: "the folder doesn't load: x\nNothing changed." };
    expect(summary(entry("engine.reload", refused))).toBe("refused: the folder doesn't load: x");
  });

  it("names the lanes a refused handover would have lowered", () => {
    const detail = { reason: "handover_lanes", lowered: [{ interface: "adt", before: 64, now: 32 }] };
    expect(summary(entry("engine.refused", detail))).toBe(
      "a handover can't lower lanes (adt: 64 → 32): restart instead",
    );
  });

  it("says what the engine deleted, moved and locked", () => {
    const dropped = {
      why: "past its 21 days",
      from: "2026-11-02T00:00:00+00:00",
      to: "2026-11-09T00:00:00+00:00",
      interfaces: ["adt-in", "lab-in"],
      archived: ["adt-in"],
      messages_estimate: 12000,
      bytes: 0,
    };
    expect(summary(entry("retention.purge", dropped))).toBe(
      "about 12,000 messages · 2026-11-02 to 2026-11-09 · adt-in, lab-in · archived: adt-in · past its 21 days",
    );
    const moved = { segments: 3, locked: 3, locked_until: "2033-11-02T00:00:00+00:00" };
    expect(summary(entry("archive.move", moved))).toBe("3 segments · 3 locked, the last until 2033-11-02");
  });

  it("says which retention setting changed, from what to what", () => {
    const cold = { cold: { from: null, to: { store: "offsite", after: "90d", lock: "7y" } } };
    expect(summary(entry("retention.change", cold))).toBe("cold tier: none → offsite after 90d, locked for 7y");
    const off = { archiving: { from: true, to: false } };
    expect(summary(entry("retention.change", off))).toBe("archive: on → off");
    expect(summary(entry("retention.change", { from: 49, to: 21, waiting: null }))).toBe("49 → 21 days");
  });
});
