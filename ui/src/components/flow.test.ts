import { describe, expect, it } from "vitest";
import type { Schemas } from "@/api/client";
import { stages } from "./flow";

const timing = (p50: number | null, count = 10): Schemas["Timing"] => ({
  count,
  mean_ms: p50,
  p50_ms: p50,
  p95_ms: p50 == null ? null : p50 * 2,
  p99_ms: p50 == null ? null : p50 * 3,
});

const received = { received: 10, duplicates: 0, store_failures: 0, receive: timing(2) } as Schemas["InterfaceCounts"];
const destination = {
  sent: 10,
  filtered: 0,
  quarantined: 0,
  retries: 0,
  latency: timing(40),
  wait: timing(10),
  transform: timing(3),
  send: timing(25),
} as Schemas["DestinationCounts"];

describe("stages", () => {
  it("puts each stage's quantile in order, with its share of their total", () => {
    const s = stages(received, destination, "p50");
    expect(s.map((x) => [x.key, x.ms])).toEqual([
      ["receive", 2],
      ["wait", 10],
      ["code", 3],
      ["send", 25],
    ]);
    expect(s[3]?.share).toBeCloseTo(25 / 40);
    expect(stages(received, destination, "p99")[1]?.ms).toBe(30);
  });

  it("leaves out what wasn't measured: nothing sent yet, a respond-mode interface", () => {
    const s = stages({ ...received, receive: null }, { ...destination, send: timing(null, 0) }, "p95");
    expect(s.map((x) => x.ms)).toEqual([null, 20, 6, null]);
    expect(s[0]?.share).toBe(0);
    expect(s[1]?.share).toBeCloseTo(20 / 26);
  });
});
