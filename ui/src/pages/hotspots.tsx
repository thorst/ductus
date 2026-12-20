import { keepPreviousData, useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { getRouteApi, Link } from "@tanstack/react-router";
import { CircleAlert, CircleCheck, CirclePause, TriangleAlert } from "lucide-react";
import { useState } from "react";
import type { Schemas } from "@/api/client";
import { hotspots, loaded, traffic } from "@/api/queries";
import { HiddenKey } from "@/components/hidden-key";
import { Loaded, PageHeader } from "@/components/page";
import { LoadMore } from "@/components/paged";
import { Button } from "@/components/ui/button";
import { Card, CardBody, CardHeader, CardTitle } from "@/components/ui/card";
import { Table, Td, Th } from "@/components/ui/table";
import { count, duration } from "@/lib/format";
import { cn } from "@/lib/utils";

const route = getRouteApi("/app/hotspots");

/**
 * Where each backlog sits: the lanes messages wait in (the ordering key's hash), the first
 * message of each, and which worker a failing message holds up. Opened from a stalled or behind
 * destination, or on its own for every destination with messages waiting.
 */
export function HotspotsPage() {
  const search = route.useSearch();
  const [allLanes, setAllLanes] = useState(false);
  const query = useInfiniteQuery({
    ...hotspots(search.interface, allLanes ? 1000 : 20),
    placeholderData: keepPreviousData,
  });
  // Most waiting first: one whose backlog changed between two pages can come in both (it stays where it came first).
  const seen = new Set<string>();
  const shown = loaded(query.data, (p) => p.destinations).filter((d) => {
    const key = `${d.interface}/${d.destination}`;
    if (seen.has(key) || (search.destination && d.destination !== search.destination)) return false;
    seen.add(key);
    return true;
  });
  const what = search.interface ? `${search.interface}${search.destination ? ` → ${search.destination}` : ""}` : null;
  return (
    <>
      <PageHeader
        title={what ? `Hotspots: ${what}` : "Hotspots"}
        actions={
          <Button variant="ghost" onClick={() => void query.refetch()}>
            Refresh
          </Button>
        }
      >
        Where messages wait, and what's holding them. Each worker sends its lanes one message at a time, in order: a
        message that keeps failing holds up every lane of its worker.
      </PageHeader>
      {search.interface && <Traffic name={search.interface} />}
      <Loaded query={query}>
        {() =>
          shown.length === 0 ? (
            <p className="flex items-center gap-2 text-sm text-ok">
              <CircleCheck aria-hidden className="size-5" />
              Nothing waiting{what ? ` for ${what}` : ""}.
            </p>
          ) : (
            <div className="space-y-6">
              {what && (
                <p className="text-sm">
                  <Link to="/hotspots" search={{}}>
                    Every destination
                  </Link>
                </p>
              )}
              {shown.map((d) => (
                <DestinationHotspots
                  key={`${d.interface}/${d.destination}`}
                  d={d}
                  keysHidden={query.data?.pages[0]?.keys_hidden ?? false}
                  onAllLanes={allLanes ? undefined : () => setAllLanes(true)}
                />
              ))}
              <LoadMore query={query} shown={shown.length} of={query.data?.pages[0]?.matched} />
            </div>
          )
        }
      </Loaded>
    </>
  );
}

function DestinationHotspots({
  d,
  keysHidden,
  onAllLanes,
}: {
  d: Schemas["DestinationHotspots"];
  keysHidden: boolean;
  onAllLanes?: () => void;
}) {
  const name = `${d.interface} → ${d.destination}`;
  const more = d.findings.filter((f) => !d.summary.includes(f.text));
  return (
    <Card aria-label={name}>
      <CardHeader>
        <CardTitle>
          <Link to="/interfaces/$name" params={{ name: d.interface }}>
            {name}
          </Link>
        </CardTitle>
        <span className="text-xs text-muted">
          {count(d.lanes_total)} {d.lanes_total === 1 ? "lane" : "lanes"} · {count(d.workers_total)}{" "}
          {d.workers_total === 1 ? "worker" : "workers"}
        </span>
      </CardHeader>
      <CardBody className="space-y-4">
        <p
          className={cn("flex gap-2 text-sm", d.findings.length > 0 && "rounded-md border border-bad/40 bg-bad/10 p-3")}
        >
          {d.paused ? (
            <CirclePause aria-hidden className="mt-0.5 size-4 shrink-0 text-paused" />
          ) : (
            d.findings.length > 0 && <CircleAlert aria-hidden className="mt-0.5 size-4 shrink-0 text-bad" />
          )}
          <span>{d.summary}</span>
        </p>
        {/* The summary says the worst finding already; any others are listed. */}
        {more.length > 0 && (
          <ul aria-label="More findings" className="space-y-2">
            {more.map((f, n) => (
              <li key={n} className="flex gap-2 rounded-md border border-bad/40 bg-bad/10 p-3 text-sm">
                <CircleAlert aria-hidden className="mt-0.5 size-4 shrink-0 text-bad" />
                <span>{f.text}</span>
              </li>
            ))}
          </ul>
        )}
        {d.workers.length > 1 && <Workers workers={d.workers} lanes={d.lanes} />}
      </CardBody>
      <Lanes d={d} keysHidden={keysHidden} onAllLanes={onAllLanes} />
    </Card>
  );
}

function Workers({ workers, lanes }: { workers: Schemas["WorkerInfo"][]; lanes: Schemas["LaneInfo"][] }) {
  const most = Math.max(...workers.map((w) => w.waiting));
  // A lane as configured ("lane 8", "old lane 40"), by its stored number.
  const name = (n: number) => lanes.find((l) => l.lane === n)?.name ?? `lane ${n}`;
  return (
    <div>
      <h3 className="mb-2 text-xs font-medium tracking-wide text-muted uppercase">Workers</h3>
      <ul className="space-y-1.5">
        {workers.map((w) => (
          <li key={w.worker} className="grid grid-cols-[6rem_1fr_auto] items-center gap-3 text-sm">
            <span>Worker {w.worker}</span>
            {/* The bar is a picture of the numbers beside it, never the only way to read them. */}
            <span aria-hidden className="h-2 rounded-full bg-hover">
              <span
                className={cn("block h-2 rounded-full", w.blocked_by != null ? "bg-bad" : "bg-accent")}
                style={{ width: `${Math.max(2, (w.waiting / most) * 100)}%` }}
              />
            </span>
            <span className="tabular-nums">
              {count(w.waiting)} in {count(w.lanes_waiting)} {w.lanes_waiting === 1 ? "lane" : "lanes"}
              {w.blocked_by != null && <span className="text-bad"> · blocked by {name(w.blocked_by)}</span>}
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}

function Lanes({
  d,
  keysHidden,
  onAllLanes,
}: {
  d: Schemas["DestinationHotspots"];
  keysHidden: boolean;
  onAllLanes?: () => void;
}) {
  const more = d.lanes_waiting - d.lanes.length;
  return (
    <>
      <Table aria-label={`Lanes waiting for ${d.destination}`}>
        <thead>
          <tr>
            <Th className="text-right">Lane</Th>
            <Th className="text-right">Worker</Th>
            <Th className="text-right">Waiting</Th>
            <Th>First message</Th>
            <Th>Key</Th>
            <Th>Waiting for</Th>
            <Th className="text-right">Attempts</Th>
            <Th>Last error</Th>
          </tr>
        </thead>
        <tbody>
          {/* The engine lists the most waiting first; a lane its worker is retrying comes first here. */}
          {[...d.lanes]
            .sort((a, b) => Number(b.head.attempts > 0) - Number(a.head.attempts > 0))
            .map((l) => (
              <tr key={l.lane} className={cn(l.head.attempts > 0 && "bg-bad/5")}>
                <Td className="text-right tabular-nums whitespace-nowrap">
                  {l.old ? (
                    <span className="text-muted">old {l.name.replace("old lane ", "")}</span>
                  ) : (
                    l.name.replace("lane ", "")
                  )}
                </Td>
                <Td className="text-right tabular-nums">{l.worker ?? <span className="text-bad">none</span>}</Td>
                <Td className="text-right tabular-nums">{count(l.waiting)}</Td>
                <Td>
                  <Link to="/messages/$id" params={{ id: l.head.id }} className="font-mono">
                    {l.head.id}
                  </Link>
                </Td>
                <Td className="font-mono text-xs">
                  <HiddenKey value={l.head.ordering_key} hidden={keysHidden} />
                </Td>
                <Td className="tabular-nums">{duration(l.head.waiting_seconds)}</Td>
                <Td className={cn("text-right tabular-nums", l.head.attempts > 0 && "font-semibold text-bad")}>
                  {l.head.attempts}
                </Td>
                <Td className="max-w-md text-xs break-words">
                  {/* A held lane's first message isn't being tried: say what it waits for. */}
                  {l.held ? <span className="text-muted">{l.held}</span> : (l.head.last_error ?? "")}
                </Td>
              </tr>
            ))}
        </tbody>
      </Table>
      {more > 0 && (
        <p className="flex flex-wrap items-center gap-3 px-4 py-3 text-xs text-muted">
          {count(more)} more {more === 1 ? "lane" : "lanes"} with fewer waiting.
          {onAllLanes && (
            <Button size="sm" variant="outline" onClick={onAllLanes}>
              Show every lane
            </Button>
          )}
        </p>
      )}
    </>
  );
}

/**
 * Where an interface's latest messages went (1.2.7): each lane is sent by one worker per destination, one message at
 * a time, so a lane that gets most of the messages is sent no faster than one worker sends. Usually one key sending
 * far more than the rest. The bars are a picture of the numbers beside them, never the only way to read them.
 */
function Traffic({ name }: { name: string }) {
  const query = useQuery({ ...traffic(name), placeholderData: keepPreviousData });
  const [allLanes, setAllLanes] = useState(false);
  return (
    <Loaded query={query}>
      {(t) => {
        const lanes = allLanes ? t.lanes : t.lanes.slice(0, 10);
        const most = Math.max(1, ...t.lanes.map((l) => l.messages));
        const clustered = t.members.length > 0;
        return (
          <Card aria-label={`Traffic: ${name}`} className="mb-6">
            <CardHeader>
              <CardTitle>Traffic</CardTitle>
              <span className="text-xs text-muted">
                the latest {count(t.seen)} {t.seen === 1 ? "message" : "messages"} · {count(t.lanes_total)}{" "}
                {t.lanes_total === 1 ? "lane" : "lanes"} · {count(t.workers_total)}{" "}
                {t.workers_total === 1 ? "worker" : "workers"}
              </span>
            </CardHeader>
            <CardBody className="space-y-4">
              <p className={cn("flex gap-2 text-sm", t.hot && "rounded-md border border-warn/40 bg-warn/10 p-3")}>
                {t.hot && <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0 text-warn" />}
                <span>
                  {t.summary}
                  {t.hot && ". One lane carries most of it: its messages wait behind each other, one at a time."}
                </span>
              </p>
              {t.keyed && t.seen > 0 && (
                <div className="grid gap-6 lg:grid-cols-2">
                  <div>
                    <h3 className="mb-2 text-xs font-medium tracking-wide text-muted uppercase">Lanes</h3>
                    <ul aria-label="Messages per lane" className="space-y-1.5">
                      {lanes.map((l) => (
                        <li key={l.lane} className="grid grid-cols-[7rem_1fr_auto] items-center gap-3 text-sm">
                          <span className={cn("whitespace-nowrap", l.name.startsWith("old") && "text-muted")}>
                            {l.name}
                            {l.worker != null && t.workers_total > 1 && (
                              <span className="text-xs text-muted"> · w{l.worker}</span>
                            )}
                          </span>
                          <span aria-hidden className="h-2 rounded-full bg-hover" title={`${count(l.messages)}`}>
                            <span
                              className="block h-2 rounded-full bg-accent"
                              style={{ width: `${Math.max(2, (l.messages / most) * 100)}%` }}
                            />
                          </span>
                          <span className="tabular-nums">
                            {count(l.messages)} · {percent(l.share)}
                            {clustered && <span className="text-xs text-muted"> · {l.reader ?? "nobody yet"}</span>}
                          </span>
                        </li>
                      ))}
                    </ul>
                    {t.lanes.length > 10 && !allLanes && (
                      <Button size="sm" variant="outline" className="mt-3" onClick={() => setAllLanes(true)}>
                        Show all {count(t.lanes.length)} lanes
                      </Button>
                    )}
                  </div>
                  <div className="space-y-6">
                    <Table aria-label="Busiest keys">
                      <thead>
                        <tr>
                          <Th>Key</Th>
                          <Th className="text-right">Messages</Th>
                          <Th className="text-right">Share</Th>
                          <Th>Lane</Th>
                        </tr>
                      </thead>
                      <tbody>
                        {t.keys.map((k, n) => (
                          <tr key={n}>
                            <Td className="font-mono text-xs">
                              <HiddenKey value={k.key} hidden={t.keys_hidden} />
                            </Td>
                            <Td className="text-right tabular-nums">{count(k.messages)}</Td>
                            <Td className="text-right tabular-nums">{percent(k.share)}</Td>
                            <Td className="whitespace-nowrap">
                              {t.lanes.find((l) => l.lane === k.lane)?.name ?? `lane ${k.lane}`}
                            </Td>
                          </tr>
                        ))}
                      </tbody>
                    </Table>
                    <p className="text-xs text-muted">
                      {count(t.distinct_keys)} different {t.distinct_keys === 1 ? "key" : "keys"}
                      {t.empty_keys > 0 && `; ${count(t.empty_keys)} messages with an empty key (not counted above)`}.
                    </p>
                    {clustered && (
                      <Table aria-label="Members">
                        <thead>
                          <tr>
                            <Th>Member</Th>
                            <Th>Host</Th>
                            <Th className="text-right">Lanes</Th>
                            <Th className="text-right">Messages</Th>
                            <Th className="text-right">Share</Th>
                          </tr>
                        </thead>
                        <tbody>
                          {t.members.map((m) => (
                            <tr key={m.member}>
                              <Td className="font-mono text-xs">{m.member}</Td>
                              <Td>{m.host}</Td>
                              <Td className="text-right tabular-nums">{count(m.lanes)}</Td>
                              <Td className="text-right tabular-nums">{count(m.messages)}</Td>
                              <Td className="text-right tabular-nums">{percent(m.share)}</Td>
                            </tr>
                          ))}
                        </tbody>
                      </Table>
                    )}
                  </div>
                </div>
              )}
            </CardBody>
          </Card>
        );
      }}
    </Loaded>
  );
}

/** 0.642 → "64%" (below 1%, "<1%"). */
function percent(share: number) {
  return share > 0 && share < 0.01 ? "<1%" : `${Math.round(share * 100)}%`;
}
