import { useQuery } from "@tanstack/react-query";
import { CircleCheck, Info, TriangleAlert } from "lucide-react";
import type { Schemas } from "@/api/client";
import { database } from "@/api/queries";
import { Loaded, PageHeader } from "@/components/page";
import { Card, CardBody, CardHeader, CardTitle } from "@/components/ui/card";
import { Table, Td, Th } from "@/components/ui/table";
import { ago, bytes, count, ms, timestamp } from "@/lib/format";
import { cn } from "@/lib/utils";

const SEVERITY = {
  warning: { icon: TriangleAlert, label: "Warning", className: "text-warn" },
  note: { icon: Info, label: "Note", className: "text-muted-foreground" },
} as const;

/**
 * The database's health (1.3.2): what the engine's last hourly look at its own tables found, what
 * it ran or will run (`database: { maintenance: auto }`) or what a DBA should (`report`), and the
 * tables, indexes and statements behind it.
 */
export function DatabasePage() {
  const query = useQuery(database);
  return (
    <>
      <PageHeader title="Database">
        Every hour the engine reads Postgres's statistics of its own tables and indexes. With{" "}
        <code>maintenance: auto</code> it runs what they call for, one statement at a time; what holds a table only in
        its window. It never changes the server&apos;s settings or anything it didn&apos;t make.
      </PageHeader>
      <Loaded query={query}>
        {(d) => (
          <div className="space-y-6">
            <Summary d={d} />
            <Findings findings={d.findings} />
            {d.waiting.length > 0 && <Waiting waiting={d.waiting} />}
            {d.ran.length > 0 && <Ran ran={d.ran} />}
            <Tables d={d} />
            <Indexes d={d} />
            <Statements statements={d.statements} />
          </div>
        )}
      </Loaded>
    </>
  );
}

function Summary({ d }: { d: Schemas["DatabaseHealth"] }) {
  const tone = d.score >= 85 ? "text-ok" : d.score >= 55 ? "text-warn" : "text-bad";
  return (
    <Card>
      <CardBody className="flex flex-wrap items-center gap-x-10 gap-y-3">
        <div>
          <div className={cn("text-4xl font-semibold tabular-nums", tone)} aria-label={`Score ${d.score} of 100`}>
            {d.score}
          </div>
          <div className="text-sm text-muted-foreground">of 100</div>
        </div>
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
          <dt className="text-muted-foreground">Maintenance</dt>
          <dd>
            <code>{d.maintenance}</code>{" "}
            {d.maintenance === "auto" ? "(the engine runs what's needed)" : "(a DBA runs what's needed)"}
          </dd>
          <dt className="text-muted-foreground">Window</dt>
          <dd>
            {d.window} {d.window_open ? "(open now)" : ""}
          </dd>
          <dt className="text-muted-foreground">Size</dt>
          <dd>
            {bytes(d.database_bytes)}, Postgres {d.server_major}
          </dd>
          <dt className="text-muted-foreground">Read</dt>
          <dd title={timestamp(d.at)}>{ago(d.at)}</dd>
        </dl>
        {d.held_back && (
          <p role="status" className="flex gap-2 text-sm">
            <Info aria-hidden className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
            The last run did less than it could: {d.held_back}.
          </p>
        )}
      </CardBody>
    </Card>
  );
}

function Findings({ findings }: { findings: Schemas["Finding"][] }) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>Findings</CardTitle>
      </CardHeader>
      <CardBody>
        {findings.length === 0 ? (
          <p className="flex items-center gap-2 text-sm">
            <CircleCheck aria-hidden className="size-4 text-ok" /> Nothing needs doing.
          </p>
        ) : (
          <ul className="space-y-3">
            {findings.map((f) => {
              const s = SEVERITY[f.severity as keyof typeof SEVERITY] ?? SEVERITY.note;
              const Icon = s.icon;
              return (
                <li key={`${f.code} ${f.target}`} className="flex gap-2 text-sm">
                  <Icon aria-label={s.label} className={cn("mt-0.5 size-4 shrink-0", s.className)} />
                  <div className="min-w-0 space-y-1">
                    <div>
                      <span className="font-mono text-xs">{f.code}</span> <code>{f.target}</code>: {f.text}
                    </div>
                    {f.statement && (
                      <div className="text-muted-foreground">
                        {f.automatic
                          ? f.window
                            ? "The engine runs it in its window: "
                            : "The engine runs it: "
                          : "To fix it: "}
                        <code className="break-all">{f.statement}</code>
                      </div>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </CardBody>
    </Card>
  );
}

function Waiting({ waiting }: { waiting: Schemas["Waiting"][] }) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>Waiting</CardTitle>
      </CardHeader>
      <Table aria-label="Maintenance waiting">
        <thead>
          <tr>
            <Th>Task</Th>
            <Th>Needed since</Th>
            <Th>Failed tries</Th>
            <Th>Last error</Th>
          </tr>
        </thead>
        <tbody>
          {waiting.map((w) => (
            <tr key={w.task}>
              <Td>
                <code>{w.task}</code>
                <div className="text-xs text-muted-foreground">{w.why}</div>
              </Td>
              <Td title={timestamp(w.first_needed)}>{ago(w.first_needed)}</Td>
              <Td>{count(w.tries)}</Td>
              <Td className="text-xs">{w.last_error ?? "–"}</Td>
            </tr>
          ))}
        </tbody>
      </Table>
    </Card>
  );
}

function Ran({ ran }: { ran: Schemas["Ran"][] }) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>Last run</CardTitle>
      </CardHeader>
      <Table aria-label="What the last run did">
        <thead>
          <tr>
            <Th>What</Th>
            <Th>Took</Th>
            <Th>Size before → after</Th>
            <Th>Outcome</Th>
          </tr>
        </thead>
        <tbody>
          {ran.map((r) => (
            <tr key={`${r.action} ${r.target} ${r.at}`}>
              <Td>
                {r.action} <code>{r.target}</code>
              </Td>
              <Td>{ms(r.took_ms)}</Td>
              <Td>
                {bytes(r.bytes_before)} → {bytes(r.bytes_after)}
              </Td>
              <Td className="text-xs">{r.error ?? "done"}</Td>
            </tr>
          ))}
        </tbody>
      </Table>
    </Card>
  );
}

function Tables({ d }: { d: Schemas["DatabaseHealth"] }) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>
          Tables{" "}
          <span className="text-sm font-normal text-muted-foreground">
            (the largest {count(d.tables.length)} of {count(d.tables_total)})
          </span>
        </CardTitle>
      </CardHeader>
      <Table aria-label="The largest tables">
        <thead>
          <tr>
            <Th>Table</Th>
            <Th>Size</Th>
            <Th>Rows</Th>
            <Th>Dead rows</Th>
            <Th>Free (estimate)</Th>
            <Th>Last vacuum</Th>
            <Th>Last analyze</Th>
          </tr>
        </thead>
        <tbody>
          {d.tables.map((t) => (
            <tr key={t.name}>
              <Td>
                <code>{t.name}</code>
                {t.family !== t.name && <div className="text-xs text-muted-foreground">of {t.family}</div>}
              </Td>
              <Td>{bytes(t.bytes)}</Td>
              <Td>{t.rows == null ? "–" : count(Math.round(t.rows))}</Td>
              <Td>{count(t.dead_rows)}</Td>
              <Td>{t.free_share == null ? "–" : `${Math.round(t.free_share * 100)}%`}</Td>
              <Td title={timestamp(t.last_vacuum)}>{t.last_vacuum ? ago(t.last_vacuum) : "never"}</Td>
              <Td title={timestamp(t.last_analyze)}>{t.last_analyze ? ago(t.last_analyze) : "never"}</Td>
            </tr>
          ))}
        </tbody>
      </Table>
    </Card>
  );
}

function Indexes({ d }: { d: Schemas["DatabaseHealth"] }) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>
          Indexes{" "}
          <span className="text-sm font-normal text-muted-foreground">
            (the largest {count(d.indexes.length)} of {count(d.indexes_total)}; scans since{" "}
            {d.counted_since ? timestamp(d.counted_since) : "the server started"})
          </span>
        </CardTitle>
      </CardHeader>
      <Table aria-label="The largest indexes">
        <thead>
          <tr>
            <Th>Index</Th>
            <Th>Table</Th>
            <Th>Size</Th>
            <Th>Scans</Th>
            <Th>State</Th>
          </tr>
        </thead>
        <tbody>
          {d.indexes.map((i) => (
            <tr key={i.name}>
              <Td>
                <code>{i.name}</code>
              </Td>
              <Td>{i.table}</Td>
              <Td>{bytes(i.bytes)}</Td>
              <Td>{count(i.scans)}</Td>
              <Td>
                {[
                  !i.valid && "invalid",
                  i.leftover && "a rebuild's leftover copy",
                  !i.ours && !i.leftover && "not made by Ductus",
                ]
                  .filter(Boolean)
                  .join(", ") || "ok"}
              </Td>
            </tr>
          ))}
        </tbody>
      </Table>
    </Card>
  );
}

function Statements({ statements }: { statements?: Schemas["Statement"][] | null }) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>Slowest statements</CardTitle>
      </CardHeader>
      {statements == null ? (
        <CardBody className="text-sm">
          <code>pg_stat_statements</code> isn&apos;t installed in this database, so statements aren&apos;t timed. A DBA
          adds it to <code>shared_preload_libraries</code> (a restart) and runs{" "}
          <code>CREATE EXTENSION pg_stat_statements</code> in the engine&apos;s database.
        </CardBody>
      ) : (
        <Table aria-label="Slowest statements">
          <thead>
            <tr>
              <Th>Statement</Th>
              <Th>Calls</Th>
              <Th>Average</Th>
              <Th>Total</Th>
            </tr>
          </thead>
          <tbody>
            {statements.map((s) => (
              <tr key={s.query}>
                <Td>
                  <code className="line-clamp-3 text-xs break-all">{s.query}</code>
                </Td>
                <Td>{count(s.calls)}</Td>
                <Td>{ms(s.mean_ms)}</Td>
                <Td>{ms(s.total_ms)}</Td>
              </tr>
            ))}
          </tbody>
        </Table>
      )}
    </Card>
  );
}
