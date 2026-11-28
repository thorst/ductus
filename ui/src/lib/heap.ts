// An interface's JavaScript heap in words (`GET /interfaces/{name}` `isolates`).
import type { Schemas } from "@/api/client";
import { bytes, count } from "./format";

type Isolate = Schemas["InterfaceIsolate"];

/** "14.2 MB of 512.0 MB": what its objects take after the last collection, of the limit. */
export function heapUse(t: Isolate): string {
  return `${bytes(t.heap_used_bytes)} of ${bytes(t.heap_limit_bytes)}`;
}

/** ", keeps 3.1 MB": the old generation after the last full collection; none before the first one. */
export function heapKept(t: Isolate): string | undefined {
  return t.old_live_bytes > 0 ? `, keeps ${bytes(t.old_live_bytes)}` : undefined;
}

/**
 * On a pool thread that runs other interfaces' code too: "shared with 3 other interfaces: the thread's heap, not this
 * interface's alone" (V8 can't split one isolate's heap per interface). None on its own threads.
 */
export function heapShared(isolates: Isolate[]): string | undefined {
  const others = Math.max(0, ...isolates.map((t) => t.shared_with));
  if (others === 0) return undefined;
  return `shared with ${count(others)} other interface${others === 1 ? "" : "s"}: the thread's heap, not this interface's alone`;
}
