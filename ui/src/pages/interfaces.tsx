import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { getRouteApi, Link, useNavigate } from "@tanstack/react-router";
import { Search } from "lucide-react";
import { useMemo, useState } from "react";
import type { Schemas } from "@/api/client";
import { docs, interfaces, interfaceTotals, loadedInterfaces, session } from "@/api/queries";
import { DocsFilter } from "@/components/docs-values";
import { HealthBadge } from "@/components/health-badge";
import { Loaded, PageHeader } from "@/components/page";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Table, Td, Th } from "@/components/ui/table";
import { ago, count } from "@/lib/format";
import { useDebounced } from "@/lib/use-debounced";
import { cn } from "@/lib/utils";

type Row = Schemas["InterfaceStatus"] & { waiting: number; quarantined: number };

const route = getRouteApi("/app/interfaces");

export function InterfacesPage() {
  const { data: report } = useQuery(docs);
  const { data: totals } = useQuery(interfaceTotals);
  const { data: me } = useQuery(session);
  const { field, value, mine: chosen } = route.useSearch();
  const navigate = useNavigate({ from: "/interfaces" });
  const [text, setText] = useState("");
  const [onlyProblems, setOnlyProblems] = useState(false);
  const own = totals?.mine ?? 0;
  // Operators start on their own interfaces, when they own any; everyone else on all of them.
  const mine = own > 0 && (chosen ?? me?.role === "operator");
  // The engine searches and filters (a long list paged without search wouldn't help anyone).
  const q = useDebounced(text.trim());
  const query = useInfiniteQuery(
    interfaces({ q, mine, attention: onlyProblems || undefined, ...(field && value ? { field, value } : {}) }),
  );
  const rows = useMemo(
    () =>
      loadedInterfaces(query.data).map((i): Row => ({
        ...i,
        waiting: i.destinations.reduce((n, d) => n + d.pending, 0),
        quarantined: i.destinations.reduce((n, d) => n + d.quarantined, 0),
      })),
    [query.data],
  );
  const matched = query.data?.pages[0]?.matched;

  return (
    <>
      <PageHeader title="Interfaces">
        Worst first; then by name.
        {matched !== undefined &&
          totals &&
          (matched === totals.interfaces
            ? ` ${count(matched)} interfaces.`
            : ` ${count(matched)} of ${count(totals.interfaces)} match.`)}
      </PageHeader>
      <div className="mb-4 flex flex-wrap items-center gap-4">
        {own > 0 && (
          <div role="group" aria-label="Whose interfaces" className="inline-flex rounded-md border">
            {[
              { label: `Mine (${count(own)})`, on: true },
              { label: "All", on: false },
            ].map((b) => (
              <button
                key={b.label}
                type="button"
                aria-pressed={mine === b.on}
                className={cn(
                  "h-9 px-3 text-sm first:rounded-l-md last:rounded-r-md",
                  mine === b.on ? "bg-accent font-semibold text-accent-fg" : "hover:bg-hover",
                )}
                onClick={() => void navigate({ search: (s) => ({ ...s, mine: b.on }) })}
              >
                {b.label}
              </button>
            ))}
          </div>
        )}
        <div className="relative w-full max-w-sm">
          <Search aria-hidden className="pointer-events-none absolute top-2.5 left-3 size-4 text-muted" />
          <Input
            type="search"
            aria-label="Filter interfaces"
            placeholder="Filter by name, owner, host, port…"
            className="pl-9"
            value={text}
            onChange={(e) => setText(e.target.value)}
          />
        </div>
        <label className="flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            className="size-4 accent-(--accent)"
            checked={onlyProblems}
            onChange={(e) => setOnlyProblems(e.target.checked)}
          />
          Only those needing attention
        </label>
        {report && report.fields.some((f) => f.applies_to.includes("interface")) && (
          <DocsFilter
            report={{ ...report, fields: report.fields.filter((f) => f.applies_to.includes("interface")) }}
            field={field}
            value={value}
            onChange={(f, v) => void navigate({ search: (s) => ({ ...s, field: f, value: v }) })}
          />
        )}
      </div>
      <Loaded query={query}>
        {() => (
          <>
            <InterfaceTable rows={rows} />
            {query.hasNextPage && (
              <div className="mt-3 flex items-center gap-3">
                <Button
                  variant="outline"
                  size="sm"
                  disabled={query.isFetchingNextPage}
                  onClick={() => void query.fetchNextPage()}
                >
                  {query.isFetchingNextPage ? "Loading…" : "Load more"}
                </Button>
                {matched !== undefined && (
                  <span className="text-sm text-muted">
                    {count(rows.length)} of {count(matched)} listed
                  </span>
                )}
              </div>
            )}
          </>
        )}
      </Loaded>
    </>
  );
}

function InterfaceTable({ rows }: { rows: Row[] }) {
  const navigate = useNavigate();
  if (rows.length === 0) return <p className="text-sm text-muted">No interface matches.</p>;
  return (
    <div className="rounded-lg border bg-panel">
      <Table>
        <thead>
          <tr>
            <Th>Interface</Th>
            <Th>Health</Th>
            <Th>Source</Th>
            <Th className="text-right">Waiting</Th>
            <Th className="text-right">Quarantined</Th>
            <Th>Last received</Th>
            <Th>Owner</Th>
          </tr>
        </thead>
        <tbody>
          {rows.map((i) => (
            <tr
              key={i.name}
              className="cursor-pointer hover:bg-hover"
              onClick={(e) => {
                if (!(e.target instanceof HTMLAnchorElement))
                  void navigate({ to: "/interfaces/$name", params: { name: i.name } });
              }}
            >
              <Td>
                <Link to="/interfaces/$name" params={{ name: i.name }} className="font-medium">
                  {i.name}
                </Link>
                {i.description && <div className="max-w-xs truncate text-xs text-muted">{i.description}</div>}
              </Td>
              <Td>
                <HealthBadge state={i.worst} />
              </Td>
              <Td className="font-mono text-xs">{i.source}</Td>
              <Td className="text-right tabular-nums">{count(i.waiting)}</Td>
              <Td className={cn("text-right tabular-nums", i.quarantined > 0 && "font-semibold text-bad")}>
                {count(i.quarantined)}
              </Td>
              <Td className="whitespace-nowrap">{ago(i.health.last_received)}</Td>
              <Td>{i.owner ?? <span className="text-muted">–</span>}</Td>
            </tr>
          ))}
        </tbody>
      </Table>
    </div>
  );
}
