import type { Schemas } from "@/api/client";
import { count } from "@/lib/format";

/** A cluster member as the Overview's Cluster card shows it: another engine, or this one. */
export interface Member {
  host: string;
  /** Interface names, when known (another engine); this engine gives only how many. */
  interfaces: string[] | number;
  lanes: number;
  role?: string | null;
  pools?: string[] | null;
}

/** How many interface names are listed before "and N more". */
const LISTED = 8;

function interfaces(list: string[] | number): string {
  if (typeof list === "number") return list === 1 ? "1 interface" : `${count(list)} interfaces`;
  if (list.length === 0) return "no interface";
  const shown = list.slice(0, LISTED).join(", ");
  return list.length > LISTED ? `${shown} and ${count(list.length - LISTED)} more` : shown;
}

/**
 * What a member does, in one sentence: "Reads 4 lanes of adt, orders." An intake member reads no
 * lane (it listens and stores); a member reading none yet is said, since a lane count of 0 on a
 * delivering member means the coordinator hasn't leased it any (it just joined, or its pools have
 * no interface).
 */
export function memberDoes(m: Member): string {
  const what = interfaces(m.interfaces);
  let text =
    m.role === "intake"
      ? `Listens and stores for ${what}; reads no lane (role intake).`
      : m.lanes === 0
        ? `Runs ${what}; reads no lane yet.`
        : `Reads ${m.lanes === 1 ? "1 lane" : `${count(m.lanes)} lanes`} of ${what}.`;
  if (m.role === "deliver") text += " Listens for nothing (role deliver).";
  if (m.pools?.length) text += ` Pool${m.pools.length === 1 ? "" : "s"}: ${m.pools.join(", ")}.`;
  return text;
}

/** This engine's cluster and the other engines in it, from `GET /engine`; none outside a cluster. */
export function clusterOf(info: Schemas["EngineInfo"]): { name: string; others: Schemas["OtherEngine"][] } | null {
  if (!info.cluster) return null;
  return { name: info.cluster, others: info.others.filter((e) => e.cluster === info.cluster) };
}
