import { describe, expect, it } from "vitest";
import { journey, lastHop, signers, verdict, type LinkFrom } from "./link";

const direct: LinkFrom = {
  engine: "engine-a",
  interface: "adt-out",
  id: 812331,
  received_at: "2026-12-15T10:02:01.000Z",
  resend: 0,
  first: { engine: "engine-a", id: 812331, received_at: "2026-12-15T10:02:01.000Z" },
};

describe("a linked message's journey", () => {
  it("says the last hop and how long it took", () => {
    expect(lastHop(direct, "2026-12-15T10:02:03.300Z")).toBe(
      "from engine-a (adt-out, message 812331), 2.30 s on the way",
    );
    expect(lastHop({ ...direct, interface: null, resend: 2 }, "2026-12-15T10:02:01.040Z")).toBe(
      "from engine-a (message 812331, resent there 2 times), 40 ms on the way",
    );
  });

  it("says where a relayed message began, and nothing for a direct one", () => {
    expect(journey(direct, "2026-12-15T10:02:03.300Z")).toBeNull();
    const relayed = { ...direct, first: { engine: "engine-x", id: 77, received_at: "2026-12-15T10:01:59.200Z" } };
    expect(journey(relayed, "2026-12-15T10:02:03.300Z")).toBe(
      "first received by engine-x (message 77), 4.10 s before here",
    );
  });

  it("never says a negative time when the engines' clocks differ", () => {
    expect(lastHop(direct, "2026-12-15T10:02:00.000Z")).toContain("0.0 ms on the way");
  });
});

describe("what the engines signed", () => {
  const at = "2026-12-15T10:02:01.000Z";
  const steps = [
    { engine: "site-a", interface: "adt-out", id: 7, received_at: at, changed: false },
    { engine: "hub", interface: "relay", id: 9, received_at: at, changed: true },
  ];

  it("says who changed it", () => {
    expect(signers({ steps })).toBe("site-a sent it as it came, hub changed it");
  });

  it("says proven only when this engine checked", () => {
    expect(verdict({ steps })).toBe("Signed, not checked here");
    expect(verdict({ proven: true, steps })).toBe("Proven");
    expect(verdict({ proven: false, problem: "it isn't signed", steps: [] })).toBe("Not proven: it isn't signed");
  });
});
