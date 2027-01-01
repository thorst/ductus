import { useState } from "react";
import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { CircleCheck, Server } from "lucide-react";
import { clearLookups, useCanOperate, useRefresh } from "@/api/actions";
import type { Schemas } from "@/api/client";
import { ActionDialog } from "@/components/action-dialog";
import { Button } from "@/components/ui/button";
import { certificatesToRenew, engine, interfaces } from "@/api/queries";
import { AlertItem, useOpenAlerts } from "@/components/alerts";
import { CertificateDays } from "@/components/certificates";
import { HealthBadge } from "@/components/health-badge";
import { Loaded, PageHeader } from "@/components/page";
import { Card, CardBody, CardHeader, CardTitle } from "@/components/ui/card";
import { Table, Td, Th } from "@/components/ui/table";
import { count, duration, ms, timestamp } from "@/lib/format";
import { place } from "@/lib/certificates";
import { clusterOf, memberDoes } from "@/lib/cluster";
import { deployedBy } from "@/lib/deployment";
import { describe, problems } from "@/lib/health";
import { cn } from "@/lib/utils";

export function OverviewPage() {
  const info = useQuery(engine);
  // Worst first: everything not ok is at the top of the first page.
  const list = useInfiniteQuery({ ...interfaces({}, ATTENTION_ROWS), select: (d) => d.pages[0] });
  return (
    <>
      <PageHeader title="Overview">
        {info.data && (
          <>
            {count(info.data.interfaces)} interfaces · up {duration(info.data.uptime_seconds)}
            {info.data.handover && (
              <>
                {" "}
                · took over from v{info.data.handover.from_version} at {timestamp(info.data.handover.at)} (sending
                paused {ms(info.data.handover.sending_paused_ms)})
              </>
            )}
            {info.data.deployment && (
              <span className="block">
                Deployed {timestamp(info.data.deployment.at)} {deployedBy(info.data.deployment)}
              </span>
            )}
          </>
        )}
      </PageHeader>
      <Loaded query={list}>
        {(page) => (
          <div className="space-y-6">
            {info.data && <DrainBanner drain={info.data.drain} />}
            {info.data && !info.data.holds_interfaces && <LostLockBanner />}
            <OpenAlerts />
            {info.data && <Cluster info={info.data} />}
            {info.data && (
              <OtherEngines
                others={info.data.others.filter((e) => !info.data.cluster || e.cluster !== info.data.cluster)}
              />
            )}
            <ExpiringCertificates />
            <Totals totals={page.totals} />
            <Attention page={page} />
            {info.data && (
              <Resources
                resources={info.data.resources.filter((r) => r.calls.count + r.errors + r.kept > 0)}
                lookups={info.data.lookups}
              />
            )}
          </div>
        )}
      </Loaded>
    </>
  );
}

function DrainBanner({ drain }: { drain: Schemas["DrainStatus"] }) {
  if (drain.state === "accepting") return null;
  const drained = drain.state === "drained";
  return (
    <p role="status" className="rounded-md border border-warn/40 bg-warn/10 p-4 text-sm">
      <strong>{drained ? "Drained:" : "Draining:"}</strong>{" "}
      {drained
        ? "no new messages are taken, and everything stored has been delivered."
        : `no new messages are taken; ${count(drain.pending)} deliveries still to go` +
          (drain.waiting_for.length ? ` (${drain.waiting_for.join(", ")})` : "") +
          "."}
      {drain.stop_when_drained && " The engine stops once drained."}
    </p>
  );
}

/** The engine lost the database connection that holds its interfaces (a restart or failover). */
function LostLockBanner() {
  return (
    <p role="status" className="rounded-md border border-bad/40 bg-bad/10 p-4 text-sm">
      <strong>Cut off from the database:</strong> this engine lost the connection that holds its interfaces. Sending,
      file pickup and schedules wait until it is back; receiving goes on.
    </p>
  );
}

/**
 * This engine's cluster (the official build's clustering), when it's in one: every member, this
 * engine first, with what it runs and how many lanes it reads (the coordinator leases each lane of
 * a clustered interface to one member), its role and pools. Members of other clusters, standbys
 * and engines on their own are listed under "Other engines on this database".
 */
function Cluster({ info }: { info: Schemas["EngineInfo"] }) {
  const cluster = clusterOf(info);
  if (!cluster) return null;
  const members = 1 + cluster.others.length;
  return (
    <Card aria-label={`Cluster ${cluster.name}`}>
      <CardHeader>
        <CardTitle>Cluster {cluster.name}</CardTitle>
        <span className="text-sm text-muted">{members === 1 ? "1 member" : `${count(members)} members`}</span>
      </CardHeader>
      <ul className="divide-y">
        <li className="flex flex-wrap items-baseline gap-x-3 gap-y-1 px-4 py-3 text-sm">
          <Server aria-hidden className="size-4 shrink-0 self-center text-muted" />
          <span className="font-medium">{info.host}</span>
          <span className="text-muted">
            this engine · Ductus {info.version} · since {timestamp(info.started_at)}
          </span>
          <span className="basis-full text-muted">
            {memberDoes({
              host: info.host,
              interfaces: info.interfaces,
              lanes: info.lanes ?? 0,
              role: info.role,
              pools: info.pools,
            })}
          </span>
        </li>
        {cluster.others.map((e) => (
          <li key={`${e.host}/${e.pid}`} className="flex flex-wrap items-baseline gap-x-3 gap-y-1 px-4 py-3 text-sm">
            <Server aria-hidden className="size-4 shrink-0 self-center text-muted" />
            <span className="font-medium">{e.host}</span>
            <span className="text-muted">
              Ductus {e.version} · since {timestamp(e.started_at)} · pid {e.pid}
            </span>
            <span className="basis-full text-muted">
              {memberDoes({
                host: e.host,
                interfaces: e.interfaces,
                lanes: e.lanes ?? 0,
                role: e.role,
                pools: e.pools,
              })}
            </span>
          </li>
        ))}
      </ul>
    </Card>
  );
}

/**
 * Other engines on this database and what each runs (only when there are any). An interface runs
 * on one engine at a time: a second engine with the same interface refuses to start. A standby
 * (the official build's automatic failover) runs nothing until it takes over. Members of a cluster
 * (the official build's clustering) run the same interfaces, each reading its share of the lanes.
 */
function OtherEngines({ others }: { others: Schemas["OtherEngine"][] }) {
  if (others.length === 0) return null;
  return (
    <Card aria-label="Other engines on this database">
      <CardHeader>
        <CardTitle>Other engines on this database</CardTitle>
      </CardHeader>
      <ul className="divide-y">
        {others.map((e) => (
          <li key={`${e.host}/${e.pid}`} className="flex flex-wrap items-baseline gap-x-3 gap-y-1 px-4 py-3 text-sm">
            <Server aria-hidden className="size-4 shrink-0 self-center text-muted" />
            <span className="font-medium">{e.host}</span>
            <span className="text-muted">
              Ductus {e.version} · {e.environment} · since {timestamp(e.started_at)} · pid {e.pid}
            </span>
            <span className="basis-full text-muted">
              {e.cluster && `Member of cluster ${e.cluster}. `}
              {e.standby
                ? "Standby: takes this environment's interfaces over if the engine running them ends."
                : e.interfaces.length === 0
                  ? "Runs no queued interfaces."
                  : `Runs ${e.interfaces.length === 1 ? "" : `${count(e.interfaces.length)} interfaces: `}${e.interfaces.slice(0, 8).join(", ")}${e.interfaces.length > 8 ? ` and ${count(e.interfaces.length - 8)} more` : ""}`}
            </span>
          </li>
        ))}
      </ul>
    </Card>
  );
}

/** Open alerts, worst first (only when alerts are set up and something is open). */
function OpenAlerts() {
  const { open, worst } = useOpenAlerts();
  if (open === 0) return null;
  return (
    <Card aria-label="Open alerts">
      <CardHeader>
        <CardTitle>Open alerts</CardTitle>
        <Link to="/alerts" className="text-sm">
          All alerts
        </Link>
      </CardHeader>
      <ul className="divide-y">
        {worst.map((a) => (
          <AlertItem key={a.id} alert={a} />
        ))}
      </ul>
      {open > worst.length && <CardBody className="text-sm text-muted">and {count(open - worst.length)} more</CardBody>}
    </Card>
  );
}

/** Certificates expired or within the first warning step (only when there are any). */
function ExpiringCertificates() {
  const { data } = useQuery(certificatesToRenew);
  const expiring = data?.certificates ?? [];
  const all = data?.matched ?? 0;
  if (all === 0) return null;
  return (
    <Card aria-label="Certificates expiring">
      <CardHeader>
        <CardTitle>Certificates expiring</CardTitle>
        <Link to="/connections" className="text-sm">
          All certificates
        </Link>
      </CardHeader>
      <ul className="divide-y">
        {expiring.map((c) => (
          <li
            key={`${c.resource}/${c.host}/${c.port}`}
            className="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 py-3 text-sm"
          >
            <CertificateDays certificate={c} />
            <span className="font-mono text-xs break-all">{place(c)}</span>
            <span className="text-muted">
              {c.resource}
              {c.chain_not_after && `, ends ${c.chain_not_after.slice(0, 10)}`}
            </span>
          </li>
        ))}
      </ul>
      {all > expiring.length && (
        <CardBody className="text-sm text-muted">and {count(all - expiring.length)} more</CardBody>
      )}
    </Card>
  );
}

/** The interfaces the overview reads to list what isn't ok (more: "and N more", linked). */
const ATTENTION_ROWS = 100;

function Totals({ totals }: { totals: Schemas["InterfaceTotals"] }) {
  const { waiting, oldest_waiting_seconds: oldest, quarantined, attention, stopped } = totals;
  return (
    <dl className="grid grid-cols-2 gap-4 lg:grid-cols-4">
      <Tile
        label="Interfaces"
        value={count(totals.interfaces)}
        note={stopped ? `${count(stopped)} stopped` : "all running"}
      />
      <Tile label="Need attention" value={count(attention)} tone={attention ? "bad" : "ok"} />
      <Tile label="Waiting" value={count(waiting)} note={waiting ? `oldest ${duration(oldest)}` : "nothing waiting"} />
      <Tile label="Quarantined" value={count(quarantined)} tone={quarantined ? "bad" : undefined} />
    </dl>
  );
}

function Tile({ label, value, note, tone }: { label: string; value: string; note?: string; tone?: "ok" | "bad" }) {
  return (
    <div className="rounded-lg border bg-panel p-4">
      <dt className="text-sm text-muted">{label}</dt>
      <dd
        className={cn(
          "mt-1 text-2xl font-semibold tabular-nums",
          tone === "bad" && "text-bad",
          tone === "ok" && "text-ok",
        )}
      >
        {value}
      </dd>
      {note && <dd className="mt-0.5 text-xs text-muted">{note}</dd>}
    </div>
  );
}

function Attention({ page }: { page: Schemas["InterfacePage"] }) {
  const notOk = page.interfaces.filter((i) => i.worst !== "ok");
  // A full page of problems may go on past it.
  const more = notOk.length === page.interfaces.length && page.next_before;
  const rows = notOk
    .flatMap((i) => problems(i).map((p) => ({ ...p, iface: i.name })))
    .sort((a, b) => describe(b.state).rank - describe(a.state).rank || a.iface.localeCompare(b.iface));
  return (
    <Card aria-label="Needs attention">
      <CardHeader>
        <CardTitle>Needs attention</CardTitle>
        {more && (
          <Link to="/interfaces" search={{ mine: false }} className="text-sm">
            All interfaces, worst first
          </Link>
        )}
      </CardHeader>
      {rows.length === 0 ? (
        <CardBody className="flex items-center gap-2 text-sm text-ok">
          <CircleCheck aria-hidden className="size-5" />
          All {count(page.totals.interfaces)} interfaces are ok.
        </CardBody>
      ) : (
        <ul className="divide-y">
          {rows.map((p) => (
            <li
              key={`${p.iface}/${p.destination ?? ""}`}
              className="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 py-3"
            >
              <HealthBadge state={p.state} />
              <Link to="/interfaces/$name" params={{ name: p.iface }} className="font-medium">
                {p.iface}
                {p.destination && <span className="text-muted"> → {p.destination}</span>}
              </Link>
              <span className="text-sm text-muted">{p.summary}</span>
            </li>
          ))}
        </ul>
      )}
    </Card>
  );
}

function Resources({ resources, lookups }: { resources: Schemas["ResourceCalls"][]; lookups: Schemas["LookupsHeld"] }) {
  const kept = resources.some((r) => r.kept + r.stale > 0) || lookups.answers > 0;
  if (resources.length === 0) return null;
  return (
    <Card>
      <CardHeader>
        <CardTitle>Databases and APIs</CardTitle>
        <span className="text-xs text-muted">calls from interface code since the engine started</span>
      </CardHeader>
      <Table>
        <thead>
          <tr>
            <Th>Name</Th>
            <Th>Kind</Th>
            <Th className="text-right">Calls</Th>
            <Th className="text-right">p50</Th>
            <Th className="text-right">p95</Th>
            <Th className="text-right">Failed</Th>
            {kept && <Th className="text-right">From the cache</Th>}
          </tr>
        </thead>
        <tbody>
          {resources.map((r) => (
            <tr key={`${r.kind}/${r.name}`}>
              <Td className="font-medium">{r.name}</Td>
              <Td>{r.kind}</Td>
              <Td className="text-right tabular-nums">{count(r.calls.count)}</Td>
              <Td className="text-right tabular-nums">{ms(r.calls.p50_ms)}</Td>
              <Td className="text-right tabular-nums">{ms(r.calls.p95_ms)}</Td>
              <Td className={cn("text-right tabular-nums", r.errors > 0 && "text-bad")}>{count(r.errors)}</Td>
              {kept && (
                <Td className="text-right tabular-nums">
                  {count(r.kept)}
                  {r.stale > 0 && <span className="text-warn"> + {count(r.stale)} past their time</span>}
                </Td>
              )}
            </tr>
          ))}
        </tbody>
      </Table>
      {kept && <Lookups lookups={lookups} />}
    </Card>
  );
}

/** What the shared lookup cache holds, and a way to empty it. */
function Lookups({ lookups }: { lookups: Schemas["LookupsHeld"] }) {
  const [open, setOpen] = useState(false);
  const canOperate = useCanOperate();
  const refresh = useRefresh();
  const mb = (bytes: number) => (bytes / 1024 / 1024).toFixed(1);
  return (
    <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border px-4 py-3 text-sm">
      <span className="text-muted">
        The lookup cache keeps {count(lookups.answers)} {lookups.answers === 1 ? "answer" : "answers"},{" "}
        {mb(lookups.bytes)} of {mb(lookups.limit_bytes)} MB
      </span>
      {canOperate && (
        <Button variant="outline" onClick={() => setOpen(true)}>
          Empty the lookup cache
        </Button>
      )}
      <ActionDialog
        open={open}
        onOpenChange={setOpen}
        reason={false}
        title="Empty the lookup cache"
        description="Every answer interface code kept is forgotten and asked for again when next needed: for a corrected row that can't wait for its time. Databases and APIs get more calls for a while. This engine only."
        confirm="Empty it"
        onConfirm={async () => {
          await clearLookups();
          await refresh();
        }}
      />
    </div>
  );
}
