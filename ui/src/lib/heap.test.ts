import { describe, expect, it } from "vitest";
import type { Schemas } from "@/api/client";
import { heapKept, heapShared, heapUse } from "./heap";

const MB = 1024 * 1024;

function isolate(thread: string, shared_with: number, old_live_bytes = 0): Schemas["InterfaceIsolate"] {
  return {
    thread,
    shared_with,
    heap_used_bytes: 14.2 * MB,
    heap_total_bytes: 20 * MB,
    heap_limit_bytes: 512 * MB,
    old_live_bytes,
    allocated_bytes: 900 * MB,
    minor_collections: 40,
    minor_pause_ms: 12.5,
    major_collections: 1,
    major_pause_ms: 3.1,
  };
}

describe("heap", () => {
  it("says what the heap holds of its limit, and what the code keeps once known", () => {
    expect(heapUse(isolate("pool-0", 0))).toBe("14.2 MB of 512.0 MB");
    expect(heapKept(isolate("pool-0", 0))).toBeUndefined();
    expect(heapKept(isolate("pool-0", 0, 3.1 * MB))).toBe(", keeps 3.1 MB");
  });

  it("says a pool thread's heap is shared, never a dedicated one's", () => {
    expect(heapShared([isolate("adt-w0", 0), isolate("adt-w1", 0)])).toBeUndefined();
    expect(heapShared([])).toBeUndefined();
    expect(heapShared([isolate("pool-2", 1)])).toBe(
      "shared with 1 other interface: the thread's heap, not this interface's alone",
    );
    expect(heapShared([isolate("pool-2", 1200)])).toMatch(/^shared with 1,200 other interfaces:/);
  });
});
