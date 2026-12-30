import { useInfiniteQuery, useQuery, type InfiniteData, type UseInfiniteQueryResult } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { TriangleAlert } from "lucide-react";
import { useState } from "react";
import { confirmRetention, useCanOperate, useRefresh } from "@/api/actions";
import type { Schemas } from "@/api/client";
import { loaded, retention, upcoming } from "@/api/queries";
import { ActionDialog } from "@/components/action-dialog";
import { Loaded, PageHeader } from "@/components/page";
import { ListSearch, LoadMore } from "@/components/paged";
import { Button } from "@/components/ui/button";
import { Card, CardBody, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Table, Td, Th } from "@/components/ui/table";
import { ago, bytes, count, timestamp } from "@/lib/format";
import { useDebounced } from "@/lib/use-debounced";

/** "7 days" as the engine's windows are written in interface.yaml: 1w, 3w, 7w. */
const weeks = (days: number) => (days % 7 === 0 ? `${days / 7}w (${days} days)` : `${days} days`);

/**
 * How long each interface keeps its messages, changes on their way, a shorter window waiting
 * for someone to confirm it (it deletes messages), and what retention had to keep anyway.
 */
export function RetentionPage() {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const query = useInfiniteQuery(retention({ q: useDebounced(text.trim()), busy: busy || undefined }));
  return (
    <>
      <PageHeader title="Retention">
        Each interface keeps its messages for 1, 3 or 7 weeks (<code>retention:</code> in interface.yaml). A shorter
        window deletes messages, so it waits until someone confirms it.
      </PageHeader>
      <div className="mb-4 flex flex-wrap items-center gap-4">
        <ListSearch label="Filter interfaces" placeholder="Filter by interface…" value={text} onChange={setText} />
        <label className="flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            className="size-4 accent-(--accent)"
            checked={busy}
            onChange={(e) => setBusy(e.target.checked)}
          />
          Only those changing or waiting
        </label>
      </div>
      <Loaded query={query}>
        {({ pages: [r] }) =>
          r && (
            <div className="space-y-6">
              <Interfaces query={query} />
              <HeldArea held={r.held} lastDrop={r.last_drop_at} />
              {r.kept.length > 0 && <Kept kept={r.kept} />}
              {r.cold_deletes.objects > 0 && <ColdDeletes waiting={r.cold_deletes} />}
              <Upcoming />
            </div>
          )
        }
      </Loaded>
    </>
  );
}

function Interfaces({ query }: { query: UseInfiniteQueryResult<InfiniteData<Schemas["RetentionReport"]>> }) {
  const canOperate = useCanOperate();
  const [confirming, setConfirming] = useState<Schemas["InterfaceRetention"] | null>(null);
  const interfaces = loaded(query.data, (p) => p.interfaces);
  const first = query.data?.pages[0];
  const waiting = first?.needs_confirmation ?? 0;
  const one = interfaces.find(needsConfirmation);
  const archives = interfaces.some((i) => i.archive?.enabled);
  return (
    <>
      {waiting > 0 && (
        <p role="status" className="flex gap-2 rounded-md border border-warn/40 bg-warn/10 p-3 text-sm">
          <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0 text-warn" />
          {waiting === 1 && one
            ? `${one.name} has a shorter retention or archive windows waiting for a confirmation.`
            : `${count(waiting)} interfaces have a shorter retention or archive windows waiting for a confirmation.`}
        </p>
      )}
      {interfaces.length === 0 ? (
        <p className="text-sm text-muted">No interface matches.</p>
      ) : (
        <Card>
          <Table aria-label="Retention by interface">
            <thead>
              <tr>
                <Th>Interface</Th>
                <Th>Keeps</Th>
                <Th>Configured</Th>
                <Th>Change</Th>
                {archives && <Th>Archive</Th>}
                {canOperate && <Th className="w-0" />}
              </tr>
            </thead>
            <tbody>
              {interfaces.map((i) => (
                <tr key={i.name}>
                  <Td>
                    <Link to="/interfaces/$name" params={{ name: i.name }} className="font-medium">
                      {i.name}
                    </Link>
                  </Td>
                  <Td className="tabular-nums">{weeks(i.days)}</Td>
                  <Td className="tabular-nums">{weeks(i.configured)}</Td>
                  <Td className="text-sm">
                    <ChangeText i={i} />
                  </Td>
                  {archives && (
                    <Td className="text-sm">
                      <ArchiveText archive={i.archive} />
                    </Td>
                  )}
                  {canOperate && (
                    <Td>
                      {needsConfirmation(i) && (
                        <Button size="sm" onClick={() => setConfirming(i)}>
                          Confirm
                          <span className="sr-only">
                            {" "}
                            {i.name}'s {i.needs_confirmation ? "shorter retention" : "shorter archive windows"}
                          </span>
                        </Button>
                      )}
                    </Td>
                  )}
                </tr>
              ))}
            </tbody>
          </Table>
        </Card>
      )}
      <LoadMore query={query} shown={interfaces.length} of={first?.matched} />
      {confirming && <ConfirmShorter key={confirming.name} i={confirming} onClose={() => setConfirming(null)} />}
    </>
  );
}

function ChangeText({ i }: { i: Schemas["InterfaceRetention"] }) {
  if (i.change)
    return (
      <>
        Changing from {i.change.from} to {i.change.to} days, started {ago(i.change.started_at)}
        {i.change.rows_left != null && <> · about {count(i.change.rows_left)} messages left to move</>}
        {i.waiting != null && !i.needs_confirmation && <> · then {i.waiting} days</>}
      </>
    );
  if (i.needs_confirmation && i.waiting != null)
    return (
      <span className="font-medium text-warn">
        Shorter ({i.waiting} days) waits for a confirmation
        {i.would_delete != null && <>: deletes {count(i.would_delete)} messages now</>}
      </span>
    );
  if (i.waiting != null) return <>{i.waiting} days next</>;
  return <span className="text-muted">–</span>;
}

/** A shorter retention, or shorter archive windows (1.3.3), waits for someone to confirm it. */
function needsConfirmation(i: Schemas["InterfaceRetention"]) {
  return i.needs_confirmation || i.archive?.windows_waiting != null;
}

/** `archive:` (1.3.1): how much it holds, how well it compresses, how far behind it is, and its windows. */
function ArchiveText({ archive: a }: { archive?: Schemas["InterfaceRetention"]["archive"] }) {
  if (!a?.enabled) return <span className="text-muted">–</span>;
  const behind = a.behind_s;
  return (
    <>
      {count(a.messages)} messages, {bytes(a.raw_bytes)} in {bytes(a.stored_bytes)}
      {a.stored_bytes > 0 && <> ({(a.raw_bytes / a.stored_bytes).toFixed(1)}x)</>}
      {behind == null ? (
        <> · not started yet</>
      ) : behind < 120 ? (
        <> · through now</>
      ) : behind < 7200 ? (
        <> · through {Math.floor(behind / 60)} min ago</>
      ) : (
        <span className="font-medium text-warn"> · {Math.floor(behind / 3600)} h behind</span>
      )}
      {a.waiting > 0 && <> · {count(a.waiting)} waiting for a destination</>}
      {a.windows !== "payloads forever, index forever" && <> · kept: {a.windows}</>}
      {a.windows_waiting != null && (
        <span className="font-medium text-warn"> · {a.windows_waiting} waits for a confirmation</span>
      )}
      {a.cold_segments > 0 ? (
        <>
          {" "}
          · cold tier: {count(a.cold_segments)} of {count(a.segments)} segments, {bytes(a.cold_bytes)}
          {a.cold != null && <> ({a.cold})</>}
        </>
      ) : (
        a.cold != null && <> · cold tier: {a.cold}, none moved yet</>
      )}
      {a.locked != null && (
        <>
          {" "}
          · {count(a.locked.segments)} locked, the first until {timestamp(a.locked.first_release)}, the last until{" "}
          {timestamp(a.locked.last_release)}
        </>
      )}
    </>
  );
}

/** Objects of purged cold segments (1.3.6) not deleted from their store yet, and why the last try failed. */
function ColdDeletes({ waiting }: { waiting: Schemas["ColdDeletes"] }) {
  return (
    <Card aria-label="Cold tier deletes">
      <CardHeader>
        <CardTitle>Cold tier: deletes waiting</CardTitle>
      </CardHeader>
      <CardBody className="text-sm">
        <p>
          {count(waiting.objects)} objects of purged segments wait to be deleted from their store
          {waiting.oldest != null && <>, the oldest since {new Date(waiting.oldest).toLocaleString()}</>}.
        </p>
        {waiting.last_error != null && <p className="mt-1 text-warn">The last try failed: {waiting.last_error}</p>}
      </CardBody>
    </Card>
  );
}

/** Deleting messages can't be undone: the interface's name is typed, not just clicked. */
function ConfirmShorter({ i, onClose }: { i: Schemas["InterfaceRetention"]; onClose: () => void }) {
  const [typed, setTyped] = useState("");
  const refresh = useRefresh();
  const deletes = i.would_delete != null ? `${count(i.would_delete)} messages` : "its messages";
  const hot = i.needs_confirmation && i.waiting != null;
  const archive = i.archive?.windows_waiting;
  return (
    <ActionDialog
      open
      onOpenChange={(open) => !open && onClose()}
      reason={false}
      title={hot ? `Shorten ${i.name}'s retention to ${i.waiting} days` : `Shorten ${i.name}'s archive windows`}
      description={
        <>
          {hot && (
            <>
              This deletes {deletes} older than {i.waiting} days, with their deliveries, and can't be undone. Messages
              still waiting are kept until delivered; quarantined ones are never deleted by it.{" "}
            </>
          )}
          {archive != null && (
            <>
              Its archive then keeps {archive} (now {i.archive?.windows}): what's past that is deleted within the hour,
              and can't be undone.
            </>
          )}
        </>
      }
      confirm="Delete and shorten"
      disabled={typed !== i.name}
      onConfirm={async () => {
        await confirmRetention(i.name);
        await refresh();
      }}
    >
      <label className="block text-sm">
        <span className="text-muted">
          Type <strong className="text-text">{i.name}</strong> to confirm
        </span>
        <Input className="mt-1" value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" />
      </label>
    </ActionDialog>
  );
}

function HeldArea({ held, lastDrop }: { held: Schemas["Held"]; lastDrop?: string | null }) {
  return (
    <Card aria-label="Held area">
      <CardHeader>
        <CardTitle>Held area</CardTitle>
        <span className="text-xs text-muted">
          as of the last hourly drop, {lastDrop ? timestamp(lastDrop) : "none yet"}
        </span>
      </CardHeader>
      <CardBody className="space-y-3 text-sm">
        <p className="text-muted">
          Messages past their retention that someone still needs: waiting for a destination, or quarantined and kept
          until resolved. A month goes once nothing in it is unfinished.
        </p>
        {held.messages === 0 ? (
          <p>Nothing held.</p>
        ) : (
          <>
            <p>
              {count(held.messages)} messages ({bytes(held.bytes)}): {count(held.pending)} waiting,{" "}
              {held.quarantined > 0 ? (
                <Link to="/quarantine" search={{}}>
                  {count(held.quarantined)} quarantined
                </Link>
              ) : (
                "none quarantined"
              )}
              .
            </p>
            {held.interfaces.length > 0 && (
              <ul className="list-inside list-disc">
                {held.interfaces.map((h) => (
                  <li key={h.name}>
                    <Link to="/interfaces/$name" params={{ name: h.name }} className="underline">
                      {h.name}
                    </Link>
                    : {count(h.pending)} waiting, {count(h.quarantined)} quarantined
                  </li>
                ))}
              </ul>
            )}
            <Table aria-label="Held months">
              <thead>
                <tr>
                  <Th>Month</Th>
                  <Th className="text-right">Messages</Th>
                  <Th className="text-right">Waiting</Th>
                  <Th className="text-right">Quarantined</Th>
                  <Th className="text-right">Disk</Th>
                </tr>
              </thead>
              <tbody>
                {held.months.map((m) => (
                  <tr key={m.month}>
                    <Td>{m.month}</Td>
                    <Td className="text-right tabular-nums">{count(m.messages)}</Td>
                    <Td className="text-right tabular-nums">{count(m.pending)}</Td>
                    <Td className="text-right tabular-nums">{count(m.quarantined)}</Td>
                    <Td className="text-right tabular-nums">{bytes(m.bytes)}</Td>
                  </tr>
                ))}
              </tbody>
            </Table>
          </>
        )}
      </CardBody>
    </Card>
  );
}

function Kept({ kept }: { kept: Schemas["KeptPartition"][] }) {
  return (
    <Card aria-label="Kept partitions">
      <CardHeader>
        <CardTitle>Expired, but kept</CardTitle>
        <span className="text-xs text-muted">
          waiting for a longer retention's change to move their messages, or for the archive
        </span>
      </CardHeader>
      <Table>
        <thead>
          <tr>
            <Th>Partition</Th>
            <Th className="text-right">Tier</Th>
            <Th className="text-right">Waiting</Th>
            <Th className="text-right">Quarantined</Th>
            <Th>Kept for</Th>
          </tr>
        </thead>
        <tbody>
          {kept.map((k) => (
            <tr key={k.partition}>
              <Td className="font-mono text-xs">{k.partition}</Td>
              <Td className="text-right tabular-nums">{k.tier} days</Td>
              <Td className="text-right tabular-nums">{count(k.pending)}</Td>
              <Td className="text-right tabular-nums">{count(k.quarantined)}</Td>
              <Td>
                {[
                  ...k.kept_for,
                  ...(k.archiving.length > 0 ? [`not archived yet for ${k.archiving.join(", ")}`] : []),
                ].join(", ")}
              </Td>
            </tr>
          ))}
        </tbody>
      </Table>
    </Card>
  );
}

/**
 * The next 7 days: partitions the hourly run drops (with the messages counted in them, and an
 * archive still waiting for them) and what each archive purges by its windows.
 */
function Upcoming() {
  const query = useQuery(upcoming);
  return (
    <Card aria-label="Upcoming">
      <CardHeader>
        <CardTitle>Upcoming</CardTitle>
        <span className="text-xs text-muted">what goes in the next 7 days; counted from what arrived, so about</span>
      </CardHeader>
      <CardBody className="space-y-3 text-sm">
        <Loaded query={query}>
          {(u) => (
            <>
              {u.drops.length === 0 && u.archives.length === 0 && <p>Nothing drops or is purged.</p>}
              {u.drops.length > 0 && (
                <Table aria-label="Partitions that drop">
                  <thead>
                    <tr>
                      <Th>Drops</Th>
                      <Th>Partition</Th>
                      <Th>Holds</Th>
                      <Th className="text-right">Rows</Th>
                      <Th className="text-right">Disk</Th>
                      <Th>Counted</Th>
                    </tr>
                  </thead>
                  <tbody>
                    {u.drops.map((d) => (
                      <tr key={d.partition}>
                        <Td>{d.drops_on}</Td>
                        <Td className="font-mono text-xs">{d.partition}</Td>
                        <Td>
                          {d.from} to {d.until} ({d.tier}-day tier)
                        </Td>
                        <Td className="text-right tabular-nums">
                          {d.rows_estimate != null ? `about ${count(d.rows_estimate)}` : "not counted yet"}
                        </Td>
                        <Td className="text-right tabular-nums">{bytes(d.bytes)}</Td>
                        <Td>
                          {d.interfaces.map((i) => `${i.interface} ${count(i.messages)}`).join(", ")}
                          {d.archive_behind.length > 0 && (
                            <span className="text-warn"> waits for the archive of {d.archive_behind.join(", ")}</span>
                          )}
                        </Td>
                      </tr>
                    ))}
                  </tbody>
                </Table>
              )}
              {u.archives.map((a) => {
                const payloads = a.days.reduce((n, d) => n + d.payloads, 0);
                const payloadBytes = a.days.reduce((n, d) => n + d.payload_bytes, 0);
                const index = a.days.reduce((n, d) => n + d.index, 0);
                return (
                  <p key={a.interface}>
                    Archive of {a.interface} ({a.windows}): about {count(payloads)} payloads ({bytes(payloadBytes)}) and{" "}
                    {count(index)} index rows go.
                    {a.status_rules && " Its rules by status are counted as sent."}
                  </p>
                );
              })}
              {u.counted_since && <p className="text-xs text-muted">Messages counted since {u.counted_since}.</p>}
            </>
          )}
        </Loaded>
      </CardBody>
    </Card>
  );
}
