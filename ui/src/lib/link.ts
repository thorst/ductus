// Where a message a Ductus link brought came from, in words (the message page).
import { ms } from "@/lib/format";

export interface LinkFrom {
  engine: string;
  interface?: string | null;
  id: number;
  received_at: string;
  resend: number;
  first: { engine: string; id: number; received_at: string };
}

/** How long between two times, as the engine says it ("2.30 s"); never negative (clocks differ). */
function between(from: string, to: string): string {
  return ms(Math.max(0, Date.parse(to) - Date.parse(from)));
}

/** "from engine-a (adt-out, message 812331), 2.30 s on the way": the last hop. */
export function lastHop(link: LinkFrom, receivedHere: string): string {
  const where = [link.interface, `message ${link.id}`].filter(Boolean).join(", ");
  const resent = link.resend > 0 ? `, resent there ${link.resend === 1 ? "once" : `${link.resend} times`}` : "";
  return `from ${link.engine} (${where}${resent}), ${between(link.received_at, receivedHere)} on the way`;
}

/** "first received by engine-x (message 77), 4.10 s before here", when it was relayed; else null. */
export function journey(link: LinkFrom, receivedHere: string): string | null {
  const f = link.first;
  if (f.engine === link.engine && f.id === link.id) return null;
  return `first received by ${f.engine} (message ${f.id}), ${between(f.received_at, receivedHere)} before here`;
}
