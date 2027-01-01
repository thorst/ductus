import { useInfiniteQuery, type InfiniteData, type UseInfiniteQueryResult } from "@tanstack/react-query";
import { getRouteApi, Link, useNavigate } from "@tanstack/react-router";
import { CircleDashed } from "lucide-react";
import { useState } from "react";
import type { Schemas } from "@/api/client";
import { asset, assets, loaded } from "@/api/queries";
import { AssetLink } from "@/components/asset-link";
import { Field, Loaded, PageHeader } from "@/components/page";
import { ListSearch, LoadMore } from "@/components/paged";
import { Card, CardBody, CardHeader, CardTitle } from "@/components/ui/card";
import { Table, Td, Th } from "@/components/ui/table";
import { count, timestamp } from "@/lib/format";
import { useDebounced } from "@/lib/use-debounced";

const route = getRouteApi("/app/assets");

/** Each kind's name, and its plural for the filter. */
const KINDS: Record<string, [string, string]> = {
  database: ["Database", "Databases"],
  api: ["API", "APIs"],
  sftp: ["SFTP server", "SFTP servers"],
  ldap: ["Directory", "Directories"],
  certificate: ["Certificate", "Certificates"],
  pgp: ["PGP key", "PGP keys"],
  code: ["Shared code", "Shared code"],
};
const one = (kind: string) => KINDS[kind]?.[0] ?? kind;
const many = (kind: string) => KINDS[kind]?.[1] ?? kind;

/** "1,204", "3.5", "0": messages a day. */
const rate = (n: number) => (n > 0 && n < 10 ? n.toFixed(1) : count(Math.round(n)));

/**
 * Everything interfaces share (1.4.1): resources.yaml's entries and shared code, with how many
 * interfaces use each, who owns it and what passes through. The same list as `ductus assets`.
 */
export function AssetsPage() {
  const { kind, name } = route.useSearch();
  return kind && name ? <AssetPage key={`${kind} ${name}`} kind={kind} name={name} /> : <AssetList />;
}

function AssetList() {
  const { kind, unused } = route.useSearch();
  const search = { kind, unused };
  const navigate = useNavigate({ from: "/assets" });
  const [text, setText] = useState("");
  const query = useInfiniteQuery(assets({ ...search, q: useDebounced(text.trim()) }));
  const first = query.data?.pages[0];
  return (
    <>
      <PageHeader title="Assets">
        What interfaces share: databases, APIs, servers, certificates and keys in resources.yaml, and code more than one
        interface uses. Open one before changing it, to see everything it touches.
      </PageHeader>
      <div className="mb-4 flex flex-wrap items-center gap-4">
        <ListSearch
          label="Filter assets"
          placeholder="Filter by name, vendor, owner, host…"
          value={text}
          onChange={setText}
        />
        <select
          aria-label="Kind"
          className="h-9 rounded-md border bg-panel px-2 text-sm"
          value={search.kind ?? ""}
          onChange={(e) => void navigate({ search: { ...search, kind: e.target.value || undefined }, replace: true })}
        >
          <option value="">Every kind{first && ` (${count(first.total)})`}</option>
          {Object.keys(KINDS)
            .filter((k) => k === search.kind || first?.kinds[k])
            .map((k) => (
              <option key={k} value={k}>
                {many(k)}
                {first && ` (${count(first.kinds[k] ?? 0)})`}
              </option>
            ))}
        </select>
        <label className="flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            className="size-4 accent-(--accent)"
            checked={search.unused ?? false}
            onChange={(e) =>
              void navigate({ search: { ...search, unused: e.target.checked || undefined }, replace: true })
            }
          />
          Only those nothing uses{first && ` (${count(first.unused)})`}
        </label>
      </div>
      <Loaded query={query}>{() => <List query={query} />}</Loaded>
    </>
  );
}

function List({ query }: { query: UseInfiniteQueryResult<InfiniteData<Schemas["AssetPage"]>> }) {
  const rows = loaded(query.data, (p) => p.assets);
  const first = query.data?.pages[0];
  if (first?.total === 0)
    return (
      <p className="text-sm text-muted">
        Nothing is shared yet: this project has no resources.yaml entries and no code two interfaces use.
      </p>
    );
  if (rows.length === 0) return <p className="text-sm text-muted">No asset matches.</p>;
  return (
    <>
      <Card>
        <Table aria-label="Assets">
          <thead>
            <tr>
              <Th>Name</Th>
              <Th>Kind</Th>
              <Th>Owner</Th>
              <Th className="text-right">Interfaces</Th>
              <Th className="text-right">Messages a day</Th>
              <Th>Expires</Th>
            </tr>
          </thead>
          <tbody>
            {rows.map((a) => (
              <tr key={`${a.kind} ${a.name}`}>
                <Td>
                  <AssetLink kind={a.kind} name={a.name} className="font-medium wrap-anywhere" />
                  <System asset={a} />
                </Td>
                <Td>{one(a.kind)}</Td>
                <Td>{a.owner ?? <NoOwner kind={a.kind} />}</Td>
                <Td className="text-right tabular-nums">
                  {a.unused ? <Unused /> : count(a.interfaces)}
                  {a.feeds > 0 && <div className="text-xs text-muted">feeds {count(a.feeds)} more</div>}
                  {a.unused_exports > 0 && (
                    <div className="text-xs text-warn">
                      {count(a.unused_exports)} unused {a.unused_exports === 1 ? "export" : "exports"}
                    </div>
                  )}
                  {a.engine.length > 0 && (
                    <div className="text-xs text-muted">{a.interfaces > 0 ? "and the engine" : "only the engine"}</div>
                  )}
                </Td>
                <Td className="text-right tabular-nums">{rate(a.messages_per_day)}</Td>
                <Td>
                  <Expires at={a.expires} />
                </Td>
              </tr>
            ))}
          </tbody>
        </Table>
      </Card>
      <LoadMore query={query} shown={rows.length} of={first?.matched} />
    </>
  );
}

/** The application and vendor behind it, and where it connects. */
function System({ asset: a }: { asset: Schemas["AssetInfo"] }) {
  const system = [a.application, a.vendor].filter(Boolean).join(", ");
  return (
    <>
      {system && <div className="text-xs text-muted">{system}</div>}
      {a.endpoints.length > 0 && <div className="font-mono text-xs break-all text-muted">{a.endpoints.join(", ")}</div>}
    </>
  );
}

/** Shared code has no `owner:` to fill in; a resources.yaml entry does. */
function NoOwner({ kind }: { kind: string }) {
  return kind === "code" ? null : <span className="text-muted">nobody</span>;
}

function Unused() {
  return (
    <span className="inline-flex items-center gap-1 text-warn">
      <CircleDashed aria-hidden className="size-4" />
      unused
    </span>
  );
}

const SOON_MS = 30 * 24 * 60 * 60 * 1000;

function Expires({ at }: { at?: string | null }) {
  const [now] = useState(() => Date.now());
  if (!at) return null;
  const left = Date.parse(at) - now;
  const day = timestamp(at);
  if (left <= 0) return <span className="font-medium text-bad">Expired {day}</span>;
  return <span className={left < SOON_MS ? "font-medium text-warn" : undefined}>{day}</span>;
}

/** One asset: every interface that uses it and how, those they feed, and who to tell. */
function AssetPage({ kind, name }: { kind: string; name: string }) {
  const [text, setText] = useState("");
  const query = useInfiniteQuery(asset(kind, name, useDebounced(text.trim())));
  return (
    <>
      <PageHeader title={<span className="break-all">{name}</span>}>
        {one(kind)} ·{" "}
        <Link to="/assets" search={{}}>
          every asset
        </Link>
      </PageHeader>
      <Loaded query={query}>
        {(data) => (
          <div className="space-y-6">
            <Summary detail={data.pages[0]!} />
            <Owners detail={data.pages[0]!} />
            <Exports detail={data.pages[0]!} />
            <Users query={query} text={text} onSearch={setText} />
          </div>
        )}
      </Loaded>
    </>
  );
}

function Summary({ detail }: { detail: Schemas["AssetDetail"] }) {
  const a = detail.asset;
  return (
    <Card aria-label="About">
      <CardBody>
        {a.unused && (
          <p role="status" className="mb-4 text-sm">
            <Unused /> No interface uses it, and nothing in ductus.yaml does. Code that works a name out as it runs (
            <code>db(name)</code>) can&apos;t be seen here: search the project for it before removing it.
          </p>
        )}
        <dl className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
          <Field label="Used by">
            {count(a.interfaces)} {a.interfaces === 1 ? "interface" : "interfaces"}
            {a.feeds > 0 && `, which feed ${count(a.feeds)} more`}
          </Field>
          <Field label="Messages a day">{rate(a.messages_per_day)} (average of the last 7 whole days)</Field>
          {a.kind !== "code" && <Field label="Owner">{a.owner ?? <NoOwner kind={a.kind} />}</Field>}
          {(a.application || a.vendor) && (
            <Field label="System">{[a.application, a.vendor].filter(Boolean).join(", ")}</Field>
          )}
          {a.endpoints.length > 0 && (
            <Field label="Connects to">
              <span className="font-mono text-xs">{a.endpoints.join(", ")}</span>
            </Field>
          )}
          {a.expires && (
            <Field label="Certificate or key ends">
              <Expires at={a.expires} />
            </Field>
          )}
          {a.engine.length > 0 && <Field label="The engine itself">{a.engine.join("; ")}</Field>}
          {detail.versions.length > 0 && (
            <Field label={detail.versions.length === 1 ? "Version" : "Versions"}>
              <span className="font-mono text-xs">{detail.versions.join(", ")}</span>
            </Field>
          )}
        </dl>
      </CardBody>
    </Card>
  );
}

/** Who to tell before it changes. */
function Owners({ detail }: { detail: Schemas["AssetDetail"] }) {
  if (detail.owners.length === 0 && detail.unowned === 0) return null;
  return (
    <Card aria-label="Who to tell">
      <CardHeader>
        <CardTitle>Who to tell</CardTitle>
        <span className="text-xs text-muted">the owners of the interfaces that use it</span>
      </CardHeader>
      <CardBody>
        <ul className="flex flex-wrap gap-x-6 gap-y-1 text-sm">
          {detail.owners.map((o) => (
            <li key={o.owner}>
              {o.owner} <span className="text-muted">({count(o.interfaces)})</span>
            </li>
          ))}
          {detail.unowned > 0 && (
            <li className="text-warn">
              {count(detail.unowned)} {detail.unowned === 1 ? "interface names" : "interfaces name"} no owner
            </li>
          )}
        </ul>
      </CardBody>
    </Card>
  );
}

/** What a shared file exports, each with who imports it: what may change, and what may go. */
function Exports({ detail }: { detail: Schemas["AssetDetail"] }) {
  if (detail.exports.length === 0) return null;
  const more = detail.exports_total - detail.exports.length;
  return (
    <Card aria-label="Exports">
      <CardHeader>
        <CardTitle>Exports</CardTitle>
        <span className="text-xs text-muted">
          {more > 0
            ? `the first ${count(detail.exports.length)} of ${count(detail.exports_total)}`
            : "types aren't listed"}
        </span>
      </CardHeader>
      <Table aria-label="Exports">
        <thead>
          <tr>
            <Th>Name</Th>
            <Th className="text-right">Line</Th>
            <Th>Used by</Th>
          </tr>
        </thead>
        <tbody>
          {detail.exports.map((e) => (
            <tr key={e.name}>
              <Td>
                <span className={`font-mono font-medium break-all ${e.deprecated != null ? "line-through" : ""}`}>
                  {e.name}
                </span>
                {e.shape && <div className="font-mono text-xs break-all text-muted">{e.shape}</div>}
                {e.deprecated != null && (
                  <div className="text-xs text-warn">Deprecated{e.deprecated && `: ${e.deprecated}`}</div>
                )}
              </Td>
              <Td className="text-right tabular-nums">{e.line}</Td>
              <Td>
                <UsedBy export={e} />
              </Td>
            </tr>
          ))}
        </tbody>
      </Table>
    </Card>
  );
}

function UsedBy({ export: e }: { export: Schemas["AssetExport"] }) {
  if (e.interfaces > 0) {
    const more = e.interfaces - e.used_by.length;
    return (
      <span className="wrap-anywhere">
        {e.used_by.join(", ")}
        {more > 0 && ` and ${count(more)} more`}
      </span>
    );
  }
  if (e.inside) return <span className="text-muted">only this file</span>;
  return (
    <>
      <Unused />
      {e.others.length > 0 && (
        <div className="text-xs break-all text-muted">only {e.others.join(", ")}, which no interface loads</div>
      )}
    </>
  );
}

function Users({
  query,
  text,
  onSearch,
}: {
  query: UseInfiniteQueryResult<InfiniteData<Schemas["AssetDetail"]>>;
  text: string;
  onSearch: (text: string) => void;
}) {
  const rows = loaded(query.data, (p) => p.interfaces);
  const first = query.data?.pages[0];
  if (!first || first.total === 0) return null;
  return (
    <section aria-label="Interfaces" className="space-y-3">
      <ListSearch
        label="Filter interfaces"
        placeholder={
          first.exports_total > 0 ? "Filter by interface, owner, export…" : "Filter by interface, owner, how…"
        }
        value={text}
        onChange={onSearch}
      />
      {rows.length === 0 ? (
        <p className="text-sm text-muted">No interface matches.</p>
      ) : (
        <Card>
          <Table aria-label="Interfaces it touches">
            <thead>
              <tr>
                <Th>Interface</Th>
                <Th>Owner</Th>
                <Th>How</Th>
                <Th className="text-right">Messages a day</Th>
                <Th>Running version</Th>
              </tr>
            </thead>
            <tbody>
              {rows.map((i) => (
                <tr key={i.interface}>
                  <Td>
                    <Link to="/interfaces/$name" params={{ name: i.interface }} className="font-medium">
                      {i.interface}
                    </Link>
                  </Td>
                  <Td>{i.owners.length > 0 ? i.owners.join(", ") : <span className="text-muted">nobody</span>}</Td>
                  <Td className="text-xs">
                    {i.fed && <div className="text-muted">Doesn&apos;t use it; fed by one that does:</div>}
                    {i.how.map((h) => (
                      <div key={h}>{h}</div>
                    ))}
                  </Td>
                  <Td className="text-right tabular-nums">{rate(i.messages_per_day)}</Td>
                  <Td className="font-mono text-xs">{i.version}</Td>
                </tr>
              ))}
            </tbody>
          </Table>
        </Card>
      )}
      <LoadMore query={query} shown={rows.length} of={first.matched} />
    </section>
  );
}
