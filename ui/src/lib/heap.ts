// An interface's JavaScript heap in words (`GET /interfaces/{name}` `isolates`).
import type { Schemas } from "@/api/client";
import { bytes, count } from "./format";

type Isolate = Schemas["InterfaceIsolate"];

/** "14.2 MB of 512.0 MB": what its objects take after the last collection, of the limit. */
export function heapUse(t: Isolate): string {
  return `${bytes(t.heap_used_bytes)} of ${bytes(t.heap_limit_bytes)}`;
}

/**
 * ", keeps 3.1 MB": the old generation after the last full collection; none before the first one. ", keeps 7.5 MB,
 * rising" while it has risen for hours of steady traffic (`rising`).
 */
export function heapKept(t: Isolate): string | undefined {
  if (t.old_live_bytes === 0) return undefined;
  return `, keeps ${bytes(t.old_live_bytes)}${t.rising ? ", rising" : ""}`;
}

/** The engine's advice (`memory`) as a sentence: "The heap kept after each full collection rose …". */
export function heapAdvice(memory: string | null | undefined): string | undefined {
  if (!memory) return undefined;
  return memory.charAt(0).toUpperCase() + memory.slice(1) + ".";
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
