import { describe, expect, it } from "vitest";
import type { Schemas } from "@/api/client";
import { clusterOf, memberDoes } from "./cluster";

describe("memberDoes", () => {
  it("says how many lanes a member reads, of what", () => {
    expect(memberDoes({ host: "a", interfaces: ["adt", "orders"], lanes: 4 })).toBe("Reads 4 lanes of adt, orders.");
    expect(memberDoes({ host: "a", interfaces: ["adt"], lanes: 1 })).toBe("Reads 1 lane of adt.");
    expect(memberDoes({ host: "a", interfaces: 3, lanes: 12 })).toBe("Reads 12 lanes of 3 interfaces.");
  });

  it("says a member reading no lane yet, and an intake member", () => {
    expect(memberDoes({ host: "a", interfaces: ["adt"], lanes: 0 })).toBe("Runs adt; reads no lane yet.");
    expect(memberDoes({ host: "a", interfaces: ["adt"], lanes: 0, role: "intake" })).toBe(
      "Listens and stores for adt; reads no lane (role intake).",
    );
  });

  it("adds the role deliver and the pools", () => {
    expect(memberDoes({ host: "a", interfaces: 1, lanes: 2, role: "deliver", pools: ["epic"] })).toBe(
      "Reads 2 lanes of 1 interface. Listens for nothing (role deliver). Pool: epic.",
    );
    expect(memberDoes({ host: "a", interfaces: [], lanes: 0, pools: ["epic", "lab"] })).toBe(
      "Runs no interface; reads no lane yet. Pools: epic, lab.",
    );
  });

  it("lists eight interfaces, then how many more", () => {
    const ten = Array.from({ length: 10 }, (_, i) => `i${i}`);
    expect(memberDoes({ host: "a", interfaces: ten, lanes: 20 })).toBe(
      "Reads 20 lanes of i0, i1, i2, i3, i4, i5, i6, i7 and 2 more.",
    );
  });
});

describe("clusterOf", () => {
  const other = (host: string, cluster?: string): Schemas["OtherEngine"] => ({
    host,
    pid: 1,
    version: "1.2.0",
    environment: "prod",
    started_at: "2026-12-21T14:00:00Z",
    interfaces: [],
    standby: false,
    cluster,
  });

  it("is this engine's cluster with its other members only", () => {
    const info = { cluster: "east", others: [other("b", "east"), other("n"), other("w", "west")] };
    const found = clusterOf(info as Schemas["EngineInfo"]);
    expect(found?.name).toBe("east");
    expect(found?.others.map((e) => e.host)).toEqual(["b"]);
  });

  it("is none for an engine on its own", () => {
    expect(clusterOf({ others: [other("b", "east")] } as unknown as Schemas["EngineInfo"])).toBeNull();
  });
});
