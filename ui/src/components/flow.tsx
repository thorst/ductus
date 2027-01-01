import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import type { Schemas } from "@/api/client";
import { engine } from "@/api/queries";
import { AssetLink } from "@/components/asset-link";
import { Card, CardBody, CardHeader, CardTitle } from "@/components/ui/card";
import { count, ms, perMinute } from "@/lib/format";
import { cn } from "@/lib/utils";

export type Quantile = "p50" | "p95" | "p99";

/** The stages of a message's way through the engine, in order, with their colour. */
export const STAGES = [
  { key: "receive", name: "Receive", help: "read to stored and acknowledged", color: "var(--stage-1)" },
  { key: "wait", name: "Wait", help: "in the queue for this destination's worker", color: "var(--stage-2)" },
  { key: "code", name: "Code", help: "the destination's function, its lookups included", color: "var(--stage-3)" },
  { key: "send", name: "Send", help: "the receiver's time", color: "var(--stage-4)" },
] as const;

export type Stage = (typeof STAGES)[number]["key"];

function at(t: Schemas["Timing"] | null | undefined, q: Quantile): number | null {
  if (!t || t.count === 0) return null;
  return t[`${q}_ms`] ?? null;
}

/**
 * One destination's stages at a quantile, in milliseconds (none: nothing measured yet), and
 * each one's share of their total. Each stage's quantile is its own: they don't add up to a
 * message's, which is `latency`.
 */
export function stages(
  received: Schemas["InterfaceCounts"],
  d: Schemas["DestinationCounts"],
  q: Quantile,
): { key: Stage; ms: number | null; share: number }[] {
  const values: Record<Stage, number | null> = {
    receive: at(received.receive, q),
    wait: at(d.wait, q),
    code: at(d.transform, q),
    send: at(d.send, q),
  };
  const total = Object.values(values).reduce<number>((sum, v) => sum + (v ?? 0), 0);
  return STAGES.map(({ key }) => ({
    key,
    ms: values[key],
    share: total > 0 ? (values[key] ?? 0) / total : 0,
  }));
}

/**
 * Where an interface's messages go and where their time goes, since the engine started: what it
 * received, and per destination what's waiting, what it finished, its rates and a bar of its
 * stages (receive, wait, code, send) at the chosen quantile. Lookups are timed per resource,
 * below: a lookup's time is inside its destination's code.
 */
export function FlowView({ i }: { i: Schemas["InterfaceDetail"] }) {
  const [q, setQ] = useState<Quantile>("p95");
  const received = i.since_start;
  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="text-sm">
          Received <strong>{count(received.received)}</strong> since the engine started
          {received.duplicates > 0 && <>, {count(received.duplicates)} duplicates</>}
          {received.store_failures > 0 && <>, {count(received.store_failures)} not stored (the sender retries)</>}.
        </p>
        <div role="radiogroup" aria-label="Quantile" className="flex gap-1">
          {(["p50", "p95", "p99"] as const).map((value) => (
            <button
              key={value}
              type="button"
              role="radio"
              aria-checked={q === value}
              onClick={() => setQ(value)}
              className={cn(
                "rounded-md border px-2.5 py-1 text-sm",
                q === value ? "border-accent bg-accent-soft font-medium" : "text-muted hover:bg-hover",
              )}
            >
              {value}
            </button>
          ))}
        </div>
      </div>
      <Card aria-label="Destinations">
        <CardHeader>
          <CardTitle>Per destination</CardTitle>
          <ul aria-label="Stages" className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted">
            {STAGES.map((s) => (
              <li key={s.key} className="flex items-center gap-1.5" title={s.help}>
                <span aria-hidden className="inline-block size-2.5 rounded-full" style={{ background: s.color }} />
                {s.name}
              </li>
            ))}
          </ul>
        </CardHeader>
        <CardBody className="overflow-x-auto p-0">
          <table className="w-full text-sm">
            <caption className="sr-only">
              Each destination's messages and, at {q}, how long each stage took since the engine started
            </caption>
            <thead className="text-left text-xs text-muted">
              <tr className="border-b">
                <th className="px-4 py-2 font-normal">Destination</th>
                <th className="px-4 py-2 text-right font-normal">Waiting</th>
                <th className="px-4 py-2 text-right font-normal">Sent / filtered / quarantined</th>
                <th className="px-4 py-2 text-right font-normal">In / out</th>
                <th className="px-4 py-2 font-normal">Where the time goes ({q})</th>
                <th className="px-4 py-2 text-right font-normal">Receipt → sent</th>
              </tr>
            </thead>
            <tbody>
              {i.destinations.map((d) => (
                <DestinationRow key={d.name} received={received} d={d} q={q} />
              ))}
            </tbody>
          </table>
        </CardBody>
      </Card>
      <p className="text-xs text-muted">
        Each stage's {q} is its own, estimated within its timing bucket: they don't add up to a message's, which is
        Receipt → sent. A message's wait counts from when it was stored to its first try, so a backlog or a pause shows
        there.
      </p>
      <Resources q={q} />
    </div>
  );
}

function DestinationRow({
  received,
  d,
  q,
}: {
  received: Schemas["InterfaceCounts"];
  d: Schemas["DestinationStatus"];
  q: Quantile;
}) {
  const c = d.since_start;
  const parts = stages(received, c, q);
  const measured = parts.filter((p) => p.ms != null);
  const said = measured.map((p) => `${STAGES.find((s) => s.key === p.key)?.name} ${ms(p.ms)}`).join(", ");
  return (
    <tr className="border-b last:border-0">
      <th scope="row" className="px-4 py-3 text-left font-medium">
        {d.name}
      </th>
      <td className="px-4 py-3 text-right tabular-nums">{count(d.pending)}</td>
      <td className="px-4 py-3 text-right tabular-nums">
        {count(c.sent)} / {count(c.filtered)} / {count(c.quarantined)}
      </td>
      <td className="px-4 py-3 text-right whitespace-nowrap tabular-nums">
        {perMinute(d.health.recent?.received_per_min)} / {perMinute(d.health.recent?.done_per_min)}
      </td>
      <td className="min-w-64 px-4 py-3">
        {measured.length === 0 ? (
          <span className="text-muted">nothing measured yet</span>
        ) : (
          <>
            <div role="img" aria-label={`${d.name} at ${q}: ${said}`} className="flex h-2 gap-0.5">
              {parts
                .filter((p) => p.share > 0)
                .map((p) => {
                  const stage = STAGES.find((s) => s.key === p.key);
                  return (
                    <span
                      key={p.key}
                      title={`${stage?.name}: ${ms(p.ms)} (${Math.round(p.share * 100)}%), ${stage?.help}`}
                      className="h-full rounded-full"
                      style={{ width: `${p.share * 100}%`, minWidth: 4, background: stage?.color }}
                    />
                  );
                })}
            </div>
            <div className="mt-1 text-xs text-muted tabular-nums">{said}</div>
          </>
        )}
      </td>
      <td className="px-4 py-3 text-right tabular-nums">{ms(at(c.latency, q))}</td>
    </tr>
  );
}

/** Database and API calls from code, every interface's: where lookups are timed. */
function Resources({ q }: { q: Quantile }) {
  const { data } = useQuery(engine);
  const resources = data?.resources ?? [];
  if (resources.length === 0) return null;
  return (
    <Card aria-label="Lookups and calls">
      <CardHeader>
        <CardTitle>Lookups and calls from code (every interface's)</CardTitle>
      </CardHeader>
      <CardBody className="overflow-x-auto p-0">
        <table className="w-full text-sm">
          <thead className="text-left text-xs text-muted">
            <tr className="border-b">
              <th className="px-4 py-2 font-normal">Resource</th>
              <th className="px-4 py-2 text-right font-normal">Calls</th>
              <th className="px-4 py-2 text-right font-normal">{q}</th>
              <th className="px-4 py-2 text-right font-normal">Errors</th>
            </tr>
          </thead>
          <tbody>
            {resources.map((r) => (
              <tr key={`${r.kind}/${r.name}`} className="border-b last:border-0">
                <th scope="row" className="px-4 py-2 text-left font-normal">
                  <span className="font-mono">
                    {r.kind === "fetch" ? (
                      r.name
                    ) : (
                      <AssetLink kind={r.kind === "db" ? "database" : r.kind} name={r.name} />
                    )}
                  </span>{" "}
                  <span className="text-muted">({r.kind})</span>
                </th>
                <td className="px-4 py-2 text-right tabular-nums">{count(r.calls.count)}</td>
                <td className="px-4 py-2 text-right tabular-nums">{ms(at(r.calls, q))}</td>
                <td className={cn("px-4 py-2 text-right tabular-nums", r.errors > 0 && "text-bad")}>
                  {count(r.errors)}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </CardBody>
    </Card>
  );
}
