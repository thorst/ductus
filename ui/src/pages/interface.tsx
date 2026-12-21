import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { getRouteApi, Link, useNavigate } from "@tanstack/react-router";
import {
  ArrowRight,
  CircleCheck,
  CircleMinus,
  CirclePause,
  CirclePlay,
  CircleX,
  Download,
  Flame,
  Lock,
  MessageSquareText,
  RotateCcw,
} from "lucide-react";
import { useState } from "react";
import {
  endConsole,
  pause,
  pauseKey,
  resendPeriod,
  pauseLink,
  resume,
  resumeKey,
  resumeLink,
  setConsole,
  useCanOperate,
  useCanReadPayloads,
  useRefresh,
} from "@/api/actions";
import { interfaceOpenApi } from "@/api/actions";
import type { Schemas } from "@/api/client";
import { alerts, docsOf, iface, interfaceTests, keyPauses, loaded, ownersOf } from "@/api/queries";
import { ActionDialog } from "@/components/action-dialog";
import { AlertItem, isCertificate } from "@/components/alerts";
import { AllowList } from "@/components/allow-list";
import { DocFields } from "@/components/docs-values";
import { FlowView } from "@/components/flow";
import { TryPanel } from "@/components/try-panel";
import { HealthBadge } from "@/components/health-badge";
import { HistoryList } from "@/components/history-list";
import { MessageList } from "@/components/message-list";
import { OwnerReach, ownerGroup } from "@/components/owner";
import { Field, Loaded, PageHeader } from "@/components/page";
import { Button } from "@/components/ui/button";
import { Card, CardBody, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { entryNamed, fieldsFor } from "@/lib/docs";
import { ago, count, duration, ms, perMinute, timestamp } from "@/lib/format";
import { heapAdvice, heapKept, heapShared, heapUse } from "@/lib/heap";
import { worst } from "@/lib/health";
import { cn } from "@/lib/utils";

const route = getRouteApi("/app/interfaces/$name");

export function InterfacePage() {
  const { name } = route.useParams();
  const { tab, status, message } = route.useSearch();
  const navigate = useNavigate({ from: "/interfaces/$name" });
  const query = useQuery(iface(name));
  return (
    <Loaded query={query}>
      {(i) => (
        <>
          <PageHeader
            title={
              <span className="flex flex-wrap items-center gap-3">
                {i.name}
                <HealthBadge state={worst(i)} />
              </span>
            }
          >
            {i.description}
          </PageHeader>
          <Tabs
            value={tab ?? "overview"}
            onValueChange={(value) =>
              void navigate({
                search: (s) => ({
                  ...s,
                  tab:
                    value === "messages" || value === "history" || value === "flow" || value === "try"
                      ? value
                      : undefined,
                }),
              })
            }
          >
            <TabsList className="mb-6">
              <TabsTrigger value="overview">Overview</TabsTrigger>
              <TabsTrigger value="flow">Flow</TabsTrigger>
              <TabsTrigger value="messages">Messages</TabsTrigger>
              <TabsTrigger value="history">History</TabsTrigger>
              <TabsTrigger value="try">Try</TabsTrigger>
            </TabsList>
            <TabsContent value="overview">
              <Overview i={i} />
            </TabsContent>
            <TabsContent value="flow">
              <FlowView i={i} />
            </TabsContent>
            <TabsContent value="messages">
              <MessageList
                name={i.name}
                status={status}
                onStatus={(s) => void navigate({ search: (prev) => ({ ...prev, status: s }) })}
              />
            </TabsContent>
            <TabsContent value="history">
              <HistoryList name={i.name} destinations={i.destinations.map((d) => d.name)} />
            </TabsContent>
            <TabsContent value="try">
              <TryPanel i={i} message={message} />
            </TabsContent>
          </Tabs>
        </>
      )}
    </Loaded>
  );
}

function Overview({ i }: { i: Schemas["InterfaceDetail"] }) {
  const system = (s: Schemas["SystemInfo"]) =>
    [s.application, s.vendor && `(${s.vendor})`].filter(Boolean).join(" ") || "–";
  const { data: groups } = useQuery(ownersOf(i.name));
  const owner = i.owner ? ownerGroup(groups?.groups, i.name) : undefined;
  return (
    <div className="space-y-6">
      {i.state === "stopped" && (
        <p role="alert" className="rounded-md border border-bad/40 bg-bad/10 p-4 text-sm">
          <strong className="text-bad">Stopped:</strong> {i.stopped_reason}. Its messages wait until the code is fixed
          and the engine restarted.
        </p>
      )}
      {i.source_kind === "link" && <LinkPause i={i} />}
      {i.console && <ConsoleLevel i={i} console={i.console} />}
      <Card>
        <CardBody>
          <dl className="grid grid-cols-2 gap-x-6 gap-y-4 md:grid-cols-4">
            <Field label="Receives">
              {i.health.state !== "ok" && <HealthBadge state={i.health.state} className="mr-2" />}
              {i.health.summary}
            </Field>
            <Field label="Source">
              {i.source_tls ? <TlsSource tls={i.source_tls} /> : <span className="font-mono text-xs">{i.source}</span>}
              {i.source_allow && <AllowList allow={i.source_allow} />}
              {i.source_kind === "http" && <OpenApiDownload name={i.name} />}
            </Field>
            <Field label="Systems">
              {system(i.from)} <ArrowRight aria-label="to" className="inline size-3.5" /> {system(i.to)}
            </Field>
            <Field label="Owner">
              {i.owner ?? "–"}
              {owner && <OwnerReach group={owner} className="mt-0.5 flex text-xs" />}
            </Field>
            <Field label="Format">{i.format}</Field>
            <Field label="Runs">
              {i.isolation === "dedicated"
                ? `dedicated, ${i.workers} workers`
                : i.isolation === "process"
                  ? "a process of its own"
                  : "shared pool"}{" "}
              · timeout {ms(i.timeout_ms)}
            </Field>
            <Field label="Memory">
              <Isolates i={i} />
            </Field>
            <Field label="Lanes">
              {count(i.lanes.lanes)}
              {i.lanes.lanes > 1 && (
                <>
                  {" · "}
                  <Link to="/hotspots" search={{ interface: i.name }} className="underline">
                    Traffic
                  </Link>
                </>
              )}
              {i.lanes.changing && (
                <span className="mt-0.5 block text-xs text-muted">
                  {i.lanes.changing} (
                  <Link to="/hotspots" search={{ interface: i.name }} className="underline">
                    Hotspots
                  </Link>{" "}
                  shows which)
                </span>
              )}
            </Field>
            <ConsoleField i={i} />
            <Field label="Keeps messages">{i.retention_days ? `${i.retention_days} days` : "–"}</Field>
            <Field label="Received since start">
              {count(i.since_start.received)}
              {i.since_start.duplicates > 0 && ` (+${count(i.since_start.duplicates)} duplicates)`}
            </Field>
            {i.from_hosts.length > 0 && <Field label="Senders connect from">{i.from_hosts.join(", ")}</Field>}
            <Field label="Folder">
              <span className="font-mono text-xs">{i.folder}</span>
            </Field>
            {i.code && (
              <Field label="Code version">
                <span className="font-mono text-xs" title={i.code.hash}>
                  {i.code.version}
                </span>{" "}
                <span className="text-muted">
                  deployed {timestamp(i.code.since.at)} by {i.code.since.by}
                  {i.code.since.reason && `: ${i.code.since.reason}`}
                </span>
              </Field>
            )}
          </dl>
        </CardBody>
      </Card>
      <AlertsCard name={i.name} />
      <TestsCard name={i.name} />
      <DocumentationCard name={i.name} />
      <h2 className="text-base font-semibold">Destinations</h2>
      <div className="grid items-start gap-4 xl:grid-cols-2">
        {i.destinations.map((d) => (
          <DestinationCard key={d.name} interfaceName={i.name} d={d} />
        ))}
      </div>
    </div>
  );
}

/**
 * The JavaScript heap of each thread its code runs on, as of that isolate's last garbage collection: "pool-0: 14.2
 * MB of 512.0 MB, keeps 3.1 MB". A shared interface's pool thread also runs others' code, so its heap is theirs
 * together: said, since it can't be told apart per interface. While what a thread keeps rises hour after hour, the
 * engine's advice (`memory`) follows.
 */
function Isolates({ i }: { i: Schemas["InterfaceDetail"] }) {
  if (i.isolates.length === 0) return <>–</>;
  const shared = heapShared(i.isolates);
  const advice = heapAdvice(i.memory);
  return (
    <>
      {i.isolates.map((t) => (
        <span key={t.thread} className="block">
          <span className="font-mono text-xs">{t.thread}</span>: {heapUse(t)}
          <span className="text-muted" title="The old generation after the last full collection: what the code keeps">
            {heapKept(t)}
          </span>
        </span>
      ))}
      {shared && <span className="mt-0.5 block text-xs text-muted">{shared}</span>}
      {advice && (
        <span role="status" className="mt-0.5 block text-xs text-warn">
          {advice}
        </span>
      )}
    </>
  );
}

/**
 * A listener with TLS, in words beside a lock: "MLLP over TLS, clients need a certificate from hospital-ca", then
 * where it listens and the certificate it presents.
 */
function TlsSource({ tls }: { tls: Schemas["SourceTls"] }) {
  const who = tls.clients_ca
    ? `, clients need a certificate from ${tls.clients_ca}${tls.subjects.length > 0 ? ` (${tls.subjects.join(" or ")})` : ""}`
    : "";
  return (
    <>
      <span className="inline-flex items-start gap-1.5">
        <Lock aria-hidden className="mt-0.5 size-3.5 shrink-0 text-ok" />
        <span>
          {tls.protocol}
          {who}
        </span>
      </span>
      <span className="mt-0.5 block font-mono text-xs break-all">{tls.address}</span>
      <span className="block text-xs text-muted">presents {tls.certificate}</span>
    </>
  );
}

/**
 * Its alerts (its own and its destinations'), when alerts are set up: open ones with what's wrong,
 * and silencing for planned work before anything fires.
 */
function AlertsCard({ name }: { name: string }) {
  // Its own alert and its destinations': one page holds them unless it has a hundred destinations.
  const { data } = useInfiniteQuery(alerts({ interface: name }));
  if (!data?.pages[0]?.configured) return null;
  const mine = loaded(data, (p) => p.alerts).filter((a) => !isCertificate(a));
  const open = mine.filter((a) => a.state !== "ok").length;
  return (
    <Card aria-label="Alerts">
      <CardHeader>
        <CardTitle>Alerts</CardTitle>
        <span className="text-xs text-muted">{open ? `${count(open)} open` : "nothing open"}</span>
      </CardHeader>
      <ul className="divide-y">
        {mine.map((a) => (
          <AlertItem key={a.id} alert={a} link={false} />
        ))}
      </ul>
    </Card>
  );
}

function DestinationCard({ interfaceName, d }: { interfaceName: string; d: Schemas["DestinationStatus"] }) {
  const h = d.health;
  const c = d.since_start;
  const canOperate = useCanOperate();
  return (
    <Card aria-label={d.name}>
      <CardHeader>
        <div className="min-w-0">
          <CardTitle>{d.name}</CardTitle>
          <div className="truncate font-mono text-xs text-muted">{d.connector}</div>
          {d.fallback && (
            <div
              className="truncate font-mono text-xs text-muted"
              title="Where its messages go while its receiver is down"
            >
              fallback after {duration(d.fallback.after_seconds)}: {d.fallback.connector}
            </div>
          )}
        </div>
        <HealthBadge state={h.state} />
      </CardHeader>
      {canOperate && <PauseControls interfaceName={interfaceName} d={d} />}
      <CardBody className="space-y-4">
        {/* The engine's summary already says who paused it, when and why. */}
        <p className={cn("text-sm", d.paused && "flex gap-2 rounded-md border border-paused/40 bg-paused/10 p-3")}>
          {d.paused && <CirclePause aria-hidden className="mt-0.5 size-4 shrink-0 text-paused" />}
          {h.summary}
        </p>
        {d.paused_keys > 0 && <PausedKeys interfaceName={interfaceName} destination={d.name} />}
        <dl className="grid grid-cols-2 gap-x-6 gap-y-3 sm:grid-cols-4">
          <Field label="Waiting">{count(d.pending)}</Field>
          <Field label="Oldest waiting">{duration(h.oldest_waiting_seconds)}</Field>
          <Field label="Quarantined">
            {d.quarantined > 0 ? (
              <Link
                to="/quarantine"
                search={{ interface: interfaceName, destination: d.name }}
                className="font-semibold text-bad"
              >
                {count(d.quarantined)}
              </Link>
            ) : (
              count(d.quarantined)
            )}
          </Field>
          <Field label="Catching up in">{h.catch_up_seconds != null ? `~${duration(h.catch_up_seconds)}` : "–"}</Field>
          <Field label="Last sent">{ago(h.last_sent_at)}</Field>
          {d.fallback && <Field label="Sent to fallback">{count(d.fallback.sent)}</Field>}
          {/* A Ductus link: the receiving engine it sends to, a standby's said (1.2.9). */}
          {d.link && (
            <Field label="Sending to">
              <span className="font-mono">{d.link.receiver}</span>
              {d.link.standby && " (standby)"}
              {!d.link.connected && " (not connected)"}
            </Field>
          )}
          {/* Rates come after the engine's first half minute; normal after an hour watched. */}
          {h.recent && (
            <Field label="In / out, last minutes">
              {perMinute(h.recent.received_per_min)} / {perMinute(h.recent.done_per_min)}
            </Field>
          )}
          {h.normal.received_per_min != null && <Field label="Normal in">{perMinute(h.normal.received_per_min)}</Field>}
          {(h.recent?.send_ms != null || h.normal.send_ms != null) && (
            <Field label="Send now / normal">
              {ms(h.recent?.send_ms)} / {ms(h.normal.send_ms)}
            </Field>
          )}
        </dl>
        <DestinationDocs interfaceName={interfaceName} name={d.name} />
        {h.last_error && (
          <div className="rounded-md border bg-bg p-3 text-sm">
            <div className="text-xs text-muted">Last error, {ago(h.last_error.at)}</div>
            <div className="mt-1 font-mono text-xs break-words">{h.last_error.error}</div>
          </div>
        )}
        {(h.state === "stalled" || h.state === "behind") && (
          <Link
            to="/hotspots"
            search={{ interface: interfaceName, destination: d.name }}
            className="inline-flex items-center gap-1.5 text-sm font-medium"
          >
            <Flame aria-hidden className="size-4" />
            Where it's stuck
          </Link>
        )}
        <details className="text-sm">
          <summary className="cursor-pointer text-muted">Since the engine started</summary>
          <dl className="mt-3 grid grid-cols-2 gap-x-6 gap-y-3 sm:grid-cols-4">
            <Field label="Sent">{count(c.sent)}</Field>
            <Field label="Filtered">{count(c.filtered)}</Field>
            <Field label="Quarantined">{count(c.quarantined)}</Field>
            <Field label="Retries">{count(c.retries)}</Field>
            <Field label="Receipt → sent p50 / p95">
              {ms(c.latency.p50_ms)} / {ms(c.latency.p95_ms)}
            </Field>
            <Field label="Send p50 / p95">
              {ms(c.send.p50_ms)} / {ms(c.send.p95_ms)}
            </Field>
            <Field label="Transform p50 / p95">
              {ms(c.transform.p50_ms)} / {ms(c.transform.p95_ms)}
            </Field>
          </dl>
        </details>
      </CardBody>
    </Card>
  );
}

/**
 * A destination's paused keys: what each holds, and resuming one (what it held goes first, in
 * order). Which key, and why, only for callers who may read payloads: keys are usually MRNs.
 */
function PausedKeys({ interfaceName, destination }: { interfaceName: string; destination: string }) {
  const { data } = useQuery(keyPauses(interfaceName, destination));
  const canOperate = useCanOperate();
  const canReadPayloads = useCanReadPayloads();
  const refresh = useRefresh();
  const [resuming, setResuming] = useState<string | null>(null);
  if (!data || data.keys.length === 0) return null;
  return (
    <section aria-label="Paused keys" className="rounded-md border border-paused/40 bg-paused/10 p-3 text-sm">
      <p className="flex items-center gap-2 font-medium">
        <CirclePause aria-hidden className="size-4 shrink-0 text-paused" />
        {data.keys.length === 1 ? "1 key paused" : `${count(data.keys.length)} keys paused`}: the other keys go on
      </p>
      {data.keys_hidden && (
        <p className="mt-1 text-muted">
          Which keys, and why, need the payloads permission: keys are usually patient identifiers.
        </p>
      )}
      <ul className="mt-2 space-y-2">
        {data.keys.map((k, n) => {
          const key = k.key;
          return (
            <li key={key ?? n} className="flex flex-wrap items-center justify-between gap-2">
              <span>
                {key ? <span className="font-mono">{key}</span> : "A key"}:{" "}
                {k.quarantine ? "its messages are quarantined" : `holding ${count(k.held)}`}, by {k.by} at{" "}
                {timestamp(k.at)}
                {k.until ? `, until ${timestamp(k.until)}` : ""}
                {k.reason ? `: ${k.reason}` : ""}
              </span>
              {canOperate && canReadPayloads && key && (
                <Button size="sm" variant="outline" onClick={() => setResuming(key)}>
                  <CirclePlay aria-hidden />
                  Resume<span className="sr-only"> key {key}</span>
                </Button>
              )}
            </li>
          );
        })}
      </ul>
      <ActionDialog
        open={resuming !== null}
        onOpenChange={(open) => !open && setResuming(null)}
        reason={false}
        title={`Resume key ${resuming ?? ""}`}
        description="What it held is sent first, in order, then the key's new messages."
        confirm="Resume"
        onConfirm={async () => {
          if (resuming) await resumeKey(interfaceName, destination, resuming);
          await refresh();
        }}
      />
    </section>
  );
}

/**
 * Pause at once (a reason is optional and can come later: act first, explain after), add the
 * reason, or resume (the backlog goes in order); pause one key (callers who may read payloads).
 */
function PauseControls({ interfaceName, d }: { interfaceName: string; d: Schemas["DestinationStatus"] }) {
  const [dialog, setDialog] = useState<"pause" | "reason" | "resume" | "key" | "period" | null>(null);
  const [key, setKey] = useState("");
  const [quarantine, setQuarantine] = useState(false);
  const [hours, setHours] = useState("");
  const canReadPayloads = useCanReadPayloads();
  const refresh = useRefresh();
  const close = (open: boolean) => !open && setDialog(null);
  return (
    <div className="flex flex-wrap gap-2 border-b px-4 py-2">
      {d.paused ? (
        <>
          <Button size="sm" variant="outline" onClick={() => setDialog("resume")}>
            <CirclePlay aria-hidden />
            Resume<span className="sr-only"> {d.name}</span>
          </Button>
          {!d.paused.reason && (
            <Button size="sm" variant="ghost" onClick={() => setDialog("reason")}>
              <MessageSquareText aria-hidden />
              Add the reason
            </Button>
          )}
        </>
      ) : (
        <Button size="sm" variant="outline" onClick={() => setDialog("pause")}>
          <CirclePause aria-hidden />
          Pause<span className="sr-only"> {d.name}</span>
        </Button>
      )}
      {canReadPayloads && (
        <Button size="sm" variant="ghost" onClick={() => setDialog("key")}>
          <CirclePause aria-hidden />
          Pause a key<span className="sr-only"> of {d.name}</span>
        </Button>
      )}
      <Button size="sm" variant="ghost" onClick={() => setDialog("period")}>
        <RotateCcw aria-hidden />
        Resend a period<span className="sr-only"> to {d.name}</span>
      </Button>
      <ResendPeriod
        interfaceName={interfaceName}
        destination={d.name}
        open={dialog === "period"}
        onOpenChange={close}
      />
      <ActionDialog
        open={dialog === "key"}
        onOpenChange={close}
        title={`Pause a key of ${d.name}`}
        description="One ordering key's messages (a patient's, an order's) are held, in order, while every other key's are sent. Resuming sends what was held first. The pause holds across restarts."
        confirm={quarantine ? "Pause and quarantine" : "Pause the key"}
        disabled={!key.trim()}
        onConfirm={async (why) => {
          const until = hours ? new Date(Date.now() + Number(hours) * 3_600_000).toISOString() : null;
          await pauseKey(interfaceName, d.name, key.trim(), why, quarantine, until);
          setKey("");
          setQuarantine(false);
          await refresh();
        }}
      >
        <label className="block text-sm">
          <span className="text-muted">Key (the value `ordering.key` reads, such as the MRN)</span>
          <Input className="mt-1 font-mono" value={key} onChange={(e) => setKey(e.target.value)} />
        </label>
        <label className="block text-sm">
          <span className="text-muted">For</span>
          <select
            className="mt-1 block h-9 w-full rounded-md border bg-panel px-2 text-sm"
            value={hours}
            onChange={(e) => setHours(e.target.value)}
          >
            {LINK_PAUSES.map(([value, label]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </select>
        </label>
        <label className="flex items-center gap-2 text-sm">
          <input type="checkbox" checked={quarantine} onChange={(e) => setQuarantine(e.target.checked)} />
          Quarantine its messages instead, for someone to resend, correct or dismiss one by one
        </label>
      </ActionDialog>
      <ActionDialog
        open={dialog === "pause" || dialog === "reason"}
        onOpenChange={close}
        title={dialog === "reason" ? `Why is ${d.name} paused?` : `Pause ${d.name}`}
        description={
          dialog === "reason"
            ? "Kept with the pause, so everyone sees it."
            : "Nothing is sent or retried until it's resumed (a send under way finishes). Messages keep queueing in order. The pause holds across restarts; a drain doesn't wait for it."
        }
        confirm={dialog === "reason" ? "Save the reason" : "Pause"}
        onConfirm={async (why) => {
          await pause(interfaceName, d.name, why);
          await refresh();
        }}
      />
      <ActionDialog
        open={dialog === "resume"}
        onOpenChange={close}
        reason={false}
        title={`Resume ${d.name}`}
        description={`It sends the ${count(d.pending)} waiting, in order, then carries on.`}
        confirm="Resume"
        onConfirm={async () => {
          await resume(interfaceName, d.name);
          await refresh();
        }}
      />
    </div>
  );
}

/** How far back a period resend reaches, in hours: what its dialog offers. */
const RESEND_PERIODS: [string, string][] = [
  ["1", "the last hour"],
  ["4", "the last 4 hours"],
  ["24", "the last day"],
  ["168", "the last 7 days"],
  ["720", "the last 30 days"],
];

const RESEND_WHICH: [Schemas["ResendWhich"], string][] = [
  ["quarantined", "What it quarantined"],
  ["missing", "Everything it didn't get: quarantined, filtered, or from before it was added"],
  ["all", "Everything, sent too (the receiver lost what it got)"],
];

/**
 * Resending a period to one destination: choose the period, which deliveries and maybe one key,
 * Preview what would go (nothing changes), then send it. Each message goes ahead of what waits in
 * its lane, so a large one delays the destination's new messages until it's through.
 */
function ResendPeriod({
  interfaceName,
  destination,
  open,
  onOpenChange,
}: {
  interfaceName: string;
  destination: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const [hours, setHours] = useState("24");
  const [which, setWhich] = useState<Schemas["ResendWhich"]>("quarantined");
  const [key, setKey] = useState("");
  const [preview, setPreview] = useState<Schemas["PeriodResendResult"] | null>(null);
  const [since, setSince] = useState("");
  const [error, setError] = useState<string | null>(null);
  const canReadPayloads = useCanReadPayloads();
  const refresh = useRefresh();
  // Any change asks for a new Preview: what is sent is what was shown.
  const changed =
    <T,>(set: (v: T) => void) =>
    (v: T) => {
      set(v);
      setPreview(null);
    };
  const request = (dryRun: boolean, at: string, why = "") => ({
    since: at,
    which,
    key: key.trim() || null,
    dryRun,
    why,
  });
  const doPreview = async () => {
    setError(null);
    const at = new Date(Date.now() - Number(hours) * 3_600_000).toISOString();
    try {
      setPreview(await resendPeriod(interfaceName, destination, request(true, at)));
      setSince(at);
    } catch (err) {
      setError(err instanceof Error ? err.message : "The engine didn't answer.");
    }
  };
  const tooMany = preview != null && preview.messages > preview.limit;
  const parts = preview
    ? [
        [preview.quarantined, "quarantined"],
        [preview.filtered, "filtered"],
        [preview.sent, "sent"],
        [preview.none, "with no delivery yet"],
      ]
        .filter(([n]) => Number(n) > 0)
        .map(([n, what]) => `${count(Number(n))} ${what}`)
        .join(", ")
    : "";
  return (
    <ActionDialog
      open={open}
      onOpenChange={(o) => {
        if (!o) setPreview(null);
        onOpenChange(o);
      }}
      title={`Resend a period to ${destination}`}
      description="Each message keeps its id and goes ahead of what waits in its lane, so a large resend delays new messages to this destination until it's through. Waiting and key-paused messages are left alone; duplicates are never sent."
      confirm={preview ? `Resend ${count(preview.messages)} messages` : "Resend"}
      disabled={!preview || preview.messages === 0 || tooMany}
      onConfirm={async (why) => {
        await resendPeriod(interfaceName, destination, request(false, since, why));
        setPreview(null);
        await refresh();
      }}
    >
      <label className="block text-sm">
        <span className="text-muted">Received in</span>
        <select
          className="mt-1 block h-9 w-full rounded-md border bg-panel px-2 text-sm"
          value={hours}
          onChange={(e) => changed(setHours)(e.target.value)}
        >
          {RESEND_PERIODS.map(([value, label]) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </select>
      </label>
      <fieldset className="space-y-1 text-sm">
        <legend className="text-muted">Which</legend>
        {RESEND_WHICH.map(([value, label]) => (
          <label key={value} className="flex items-center gap-2">
            <input
              type="radio"
              name="which"
              value={value}
              checked={which === value}
              onChange={() => changed(setWhich)(value)}
            />
            {label}
          </label>
        ))}
      </fieldset>
      {canReadPayloads && (
        <label className="block text-sm">
          <span className="text-muted">Only one key (optional: the value `ordering.key` reads)</span>
          <Input className="mt-1 font-mono" value={key} onChange={(e) => changed(setKey)(e.target.value)} />
        </label>
      )}
      <div className="flex items-center gap-3">
        <Button type="button" size="sm" variant="outline" onClick={doPreview}>
          Preview
        </Button>
        {preview && (
          <p role="status" className="text-sm">
            {preview.messages === 0
              ? "Nothing to resend in that period."
              : `${count(preview.messages)} messages: ${parts}.`}
            {tooMany && ` At most ${count(preview.limit)} per resend: choose a shorter period.`}
          </p>
        )}
      </div>
      {error && (
        <p role="alert" className="text-sm text-bad">
          {error}
        </p>
      )}
    </ActionDialog>
  );
}

/** How long a link pause lasts, from now: what the dialog offers (none: until resumed). */
const LINK_PAUSES: [string, string][] = [
  ["", "until resumed"],
  ["1", "1 hour"],
  ["2", "2 hours"],
  ["4", "4 hours"],
  ["8", "8 hours"],
  ["24", "1 day"],
];

const CONSOLE_TIMES = [
  ["15", "15 minutes"],
  ["60", "1 hour"],
  ["240", "4 hours"],
];

/** The interface has a `console` level of its own for a while: until when, and ending it now. */
function ConsoleLevel({ i, console }: { i: Schemas["InterfaceDetail"]; console: Schemas["ConsoleInfo"] }) {
  const canOperate = useCanOperate();
  const refresh = useRefresh();
  const [ending, setEnding] = useState(false);
  return (
    <section
      aria-label="Console level"
      className="flex flex-wrap items-center justify-between gap-3 rounded-md border border-paused/40 bg-paused/10 p-3 text-sm"
    >
      <p>
        <strong>Console level {console.level}</strong> until {timestamp(console.until)}, set by {console.by}
        {console.reason && `: ${console.reason}`}.
        {console.level === "debug" &&
          " Its code's lines and errors go to the engine's log in full: they can hold patient data."}
      </p>
      {canOperate && (
        <Button size="sm" variant="outline" onClick={() => setEnding(true)}>
          End now
        </Button>
      )}
      <ActionDialog
        open={ending}
        onOpenChange={setEnding}
        title={`End ${i.name}'s own console level`}
        description="The environment's console setting applies again."
        confirm="End now"
        reason={false}
        onConfirm={async () => {
          await endConsole(i.name);
          await refresh();
        }}
      />
    </section>
  );
}

/** For operators who may read payloads: log more of this interface's code for a while. */
function ConsoleField({ i }: { i: Schemas["InterfaceDetail"] }) {
  const canOperate = useCanOperate();
  const canRead = useCanReadPayloads();
  const refresh = useRefresh();
  const [open, setOpen] = useState(false);
  const [level, setLevel] = useState("debug");
  const [minutes, setMinutes] = useState("15");
  if (!canOperate || !canRead) return null;
  const select = "mt-1 block h-9 w-full rounded-md border bg-panel px-2 text-sm";
  return (
    <Field label="Console lines">
      <Button size="sm" variant="outline" onClick={() => setOpen(true)}>
        Change for a while
      </Button>
      <ActionDialog
        open={open}
        onOpenChange={setOpen}
        title={`${i.name}'s console level for a while`}
        description="Which of its code's console lines reach the engine's log. It ends by itself, and when the engine restarts. At debug its errors are logged in full too: the log can then hold patient data."
        confirm="Change the level"
        onConfirm={async (why) => {
          await setConsole(i.name, level, Number(minutes), why);
          await refresh();
        }}
      >
        <label className="block text-sm">
          <span className="text-muted">Level</span>
          <select className={select} value={level} onChange={(e) => setLevel(e.target.value)}>
            {["debug", "info", "warn", "off"].map((l) => (
              <option key={l}>{l}</option>
            ))}
          </select>
        </label>
        <label className="block text-sm">
          <span className="text-muted">For</span>
          <select className={select} value={minutes} onChange={(e) => setMinutes(e.target.value)}>
            {CONSOLE_TIMES.map(([value, label]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </select>
        </label>
      </ActionDialog>
    </Field>
  );
}

/**
 * An HTTP interface's OpenAPI document, downloaded: for the partners who call it (`ductus api
 * doc` gives the same from the project).
 */
function OpenApiDownload({ name }: { name: string }) {
  const [failed, setFailed] = useState<string>();
  const save = async () => {
    try {
      const doc = await interfaceOpenApi(name);
      const url = URL.createObjectURL(new Blob([JSON.stringify(doc, null, 2)], { type: "application/json" }));
      const a = document.createElement("a");
      a.href = url;
      a.download = `${name}.openapi.json`;
      a.click();
      URL.revokeObjectURL(url);
      setFailed(undefined);
    } catch (e) {
      setFailed(e instanceof Error ? e.message : String(e));
    }
  };
  return (
    <span className="mt-1 block">
      <Button size="sm" variant="outline" onClick={() => void save()}>
        <Download aria-hidden />
        OpenAPI
      </Button>
      {failed && (
        <span role="alert" className="ml-2 text-xs text-bad">
          {failed}
        </span>
      )}
    </span>
  );
}

/**
 * A `source: link` interface: whether its sending engines were asked to hold their messages
 * (planned maintenance here), and, for operators, the buttons to ask it or end it.
 */
function LinkPause({ i }: { i: Schemas["InterfaceDetail"] }) {
  const canOperate = useCanOperate();
  const refresh = useRefresh();
  const [dialog, setDialog] = useState<"pause" | "reason" | "resume" | null>(null);
  const [hours, setHours] = useState("2");
  const close = (open: boolean) => !open && setDialog(null);
  const p = i.link_paused;
  if (!p && !canOperate) return null;
  return (
    <section
      aria-label="Links"
      className={cn(
        "flex flex-wrap items-center justify-between gap-3 rounded-md border p-3 text-sm",
        p && "border-paused/40 bg-paused/10",
      )}
    >
      <p className="flex gap-2">
        {p && <CirclePause aria-hidden className="mt-0.5 size-4 shrink-0 text-paused" />}
        {p ? (
          <span>
            <strong>Links paused</strong> by {p.by} at {timestamp(p.at)}
            {p.until ? `, until ${timestamp(p.until)}` : ", until resumed"}
            {p.reason ? `: ${p.reason}` : " (no reason yet)"}. Its sending engines hold their messages and say so on
            their destination&apos;s page.
          </span>
        ) : (
          <span className="text-muted">
            Sending engines send to it over the Ductus link. Before planned work here, pause its links: they hold their
            messages instead of failing and alerting.
          </span>
        )}
      </p>
      {canOperate && (
        <div className="flex flex-wrap gap-2">
          {p ? (
            <>
              <Button size="sm" variant="outline" onClick={() => setDialog("resume")}>
                <CirclePlay aria-hidden />
                Resume links
              </Button>
              {!p.reason && (
                <Button size="sm" variant="ghost" onClick={() => setDialog("reason")}>
                  <MessageSquareText aria-hidden />
                  Add the reason
                </Button>
              )}
            </>
          ) : (
            <Button size="sm" variant="outline" onClick={() => setDialog("pause")}>
              <CirclePause aria-hidden />
              Pause links
            </Button>
          )}
        </div>
      )}
      <ActionDialog
        open={dialog === "pause" || dialog === "reason"}
        onOpenChange={close}
        title={dialog === "reason" ? `Why are ${i.name}'s links paused?` : `Pause ${i.name}'s links`}
        description={
          dialog === "reason"
            ? "The sending engines show it on their destination's page."
            : "Its sending engines send nothing more and show the pause, with your reason, instead of alerting. Messages already on their way are stored. Its destinations and every other interface go on. The pause holds across restarts."
        }
        confirm={dialog === "reason" ? "Save the reason" : "Pause links"}
        onConfirm={async (why) => {
          const until =
            dialog === "pause" && hours ? new Date(Date.now() + Number(hours) * 3_600_000).toISOString() : null;
          await pauseLink(i.name, why, until);
          await refresh();
        }}
      >
        {dialog === "pause" && (
          <label className="block text-sm">
            <span className="text-muted">For</span>
            <select
              className="mt-1 block h-9 w-full rounded-md border bg-panel px-2 text-sm"
              value={hours}
              onChange={(e) => setHours(e.target.value)}
            >
              {LINK_PAUSES.map(([value, label]) => (
                <option key={value} value={value}>
                  {label}
                </option>
              ))}
            </select>
          </label>
        )}
      </ActionDialog>
      <ActionDialog
        open={dialog === "resume"}
        onOpenChange={close}
        reason={false}
        title={`Resume ${i.name}'s links`}
        description="Its sending engines send their backlog at once, in order."
        confirm="Resume links"
        onConfirm={async () => {
          await resumeLink(i.name);
          await refresh();
        }}
      />
    </section>
  );
}

/** The company's documentation fields for this interface (nothing when none are defined). */
/** One test as the gate ran it. */
type TestResult = {
  name: string;
  ok: boolean | null;
  ms?: number | null;
  error?: string | null;
  file?: string;
  line?: number;
  not_run?: string;
};

/**
 * Its tests as the gate last ran them for the release running here (1.1.4), and how the release's tests went when it
 * was made. Folder mode keeps no results: none shown.
 */
function TestsCard({ name }: { name: string }) {
  const { data } = useQuery(interfaceTests(name));
  if (!data || data.mode !== "release" || !data.release) return null;
  const checked = data.checked;
  const tests = (checked?.tests ?? []) as TestResult[];
  const made = data.when_made;
  return (
    <Card aria-label="Tests">
      <CardHeader>
        <CardTitle>Tests</CardTitle>
        <span className="text-xs text-muted">
          release{" "}
          <Link to="/releases/$id" params={{ id: data.release }} className="font-mono">
            {data.release}
          </Link>
        </span>
      </CardHeader>
      <CardBody className="space-y-3 text-sm">
        {checked ? (
          <p>
            <span className={checked.failed > 0 ? "font-medium text-bad" : "font-medium text-ok"}>
              {count(checked.passed)} passed, {count(checked.failed)} failed
              {checked.not_run > 0 && `, ${count(checked.not_run)} not run`}
            </span>{" "}
            <span className="text-muted">
              in the gate&rsquo;s check {checked.check} here,{" "}
              <span title={timestamp(checked.at)}>{ago(checked.at)}</span> by {checked.by}
            </span>
          </p>
        ) : (
          <p className="text-muted">
            No check here ran its tests for this release: a check runs the tests of what a release changes (or all, with{" "}
            <code>--all-tests</code>), and this interface didn&rsquo;t change in it.
          </p>
        )}
        {tests.length > 0 && (
          <ul className="space-y-1">
            {tests.map((t, n) => (
              <li key={`${n}-${t.name}`}>
                <span className="flex items-start gap-1.5">
                  {t.ok === true ? (
                    <CircleCheck aria-label="passed" className="mt-0.5 size-4 shrink-0 text-ok" />
                  ) : t.ok === false ? (
                    <CircleX aria-label="failed" className="mt-0.5 size-4 shrink-0 text-bad" />
                  ) : (
                    <CircleMinus aria-label="not run" className="mt-0.5 size-4 shrink-0 text-muted" />
                  )}
                  <span>
                    {t.name}
                    {t.ms != null && <span className="text-xs text-muted"> {ms(t.ms)}</span>}
                    {t.not_run && <span className="block text-xs text-muted">{t.not_run}</span>}
                    {t.error && (
                      <span className="block text-xs text-bad">
                        {t.error}
                        {t.file && ` (${t.file}${t.line ? `:${t.line}` : ""})`}
                      </span>
                    )}
                  </span>
                </span>
              </li>
            ))}
          </ul>
        )}
        {made && (
          <p className="text-xs text-muted">
            {made.ran
              ? `When the release was made, its tests (every interface's) ran: ${count(made.passed)} passed, ${count(made.failed)} failed.`
              : "The release was made without running its tests (--no-tests)."}
          </p>
        )}
      </CardBody>
    </Card>
  );
}

function DocumentationCard({ name }: { name: string }) {
  const { data: report } = useQuery(docsOf(name));
  const entry = report && entryNamed(report, "interface", name);
  const fields = report ? fieldsFor(report, "interface") : [];
  if (!report || !entry || fields.length === 0) return null;
  return (
    <Card aria-label="Documentation">
      <CardHeader>
        <CardTitle>Documentation</CardTitle>
        <Link to="/documentation" className="text-sm">
          All interfaces
        </Link>
      </CardHeader>
      <CardBody>
        <DocFields fields={fields} entry={entry} />
      </CardBody>
    </Card>
  );
}

/** A destination's own documentation fields, if the company defined any for destinations. */
function DestinationDocs({ interfaceName, name }: { interfaceName: string; name: string }) {
  const { data: report } = useQuery(docsOf(interfaceName));
  const entry = report && entryNamed(report, "destination", `${interfaceName}.${name}`);
  const fields = report ? fieldsFor(report, "destination") : [];
  if (!report || !entry || fields.length === 0) return null;
  return <DocFields fields={fields} entry={entry} className="md:grid-cols-2" />;
}
