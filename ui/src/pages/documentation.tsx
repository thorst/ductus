import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { getRouteApi, Link, useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { docs, docsFields, loaded, type DocsFilter as Filter } from "@/api/queries";
import { DocsFilter, DocValue } from "@/components/docs-values";
import { Loaded, PageHeader } from "@/components/page";
import { ListSearch, LoadMore } from "@/components/paged";
import { Table, Td, Th } from "@/components/ui/table";
import { count } from "@/lib/format";
import { missingCounts, NO_VALUE, type DocsEntry, type DocsField } from "@/lib/docs";
import { useDebounced } from "@/lib/use-debounced";

const route = getRouteApi("/app/documentation");

const LEVELS = [
  { level: "interface", title: "Interfaces" },
  { level: "destination", title: "Destinations" },
  { level: "resource", title: "Resources" },
] as const;

/** Every interface, destination and resource with the company's own documentation fields. */
export function DocumentationPage() {
  const { field, value } = route.useSearch();
  const navigate = useNavigate({ from: "/documentation" });
  const query = useQuery(docsFields);
  const [text, setText] = useState("");
  const q = useDebounced(text.trim());
  return (
    <>
      <PageHeader title="Documentation">
        The fields your company defined in <code className="font-mono text-xs">docs-schema.yaml</code>, and what each
        interface, destination and resource says. Change them in the project's files: the repository is the source of
        truth.
      </PageHeader>
      <Loaded query={query}>
        {(report) =>
          report.fields.length === 0 ? (
            <p className="text-sm">
              No fields are defined yet. Declare them in <code className="font-mono text-xs">docs-schema.yaml</code>{" "}
              (next to <code className="font-mono text-xs">ductus.yaml</code>) and give interfaces a{" "}
              <code className="font-mono text-xs">custom:</code> block.{" "}
              <code className="font-mono text-xs">ductus docs</code> shows the same in a terminal.
            </p>
          ) : (
            <div className="space-y-6">
              <Gaps
                fields={report.fields}
                onPick={(key) => void navigate({ search: { field: key, value: NO_VALUE } })}
              />
              <div className="flex flex-wrap items-center gap-4">
                <ListSearch label="Filter by name" placeholder="Filter by name…" value={text} onChange={setText} />
                <DocsFilter
                  fields={report.fields}
                  field={field}
                  value={value}
                  onChange={(f, v) => void navigate({ search: { field: f, value: v } })}
                />
              </div>
              {LEVELS.map(({ level, title }) => (
                <LevelTable
                  key={level}
                  fields={report.fields.filter((f) => f.applies_to.includes(level))}
                  filter={{ level, q, ...(field && value ? { field, value } : {}) }}
                  title={title}
                />
              ))}
            </div>
          )
        }
      </Loaded>
    </>
  );
}

/** Per required field, how many lack it; a click filters to them. */
function Gaps({ fields, onPick }: { fields: DocsField[]; onPick: (key: string) => void }) {
  const counts = missingCounts(fields);
  if (counts.length === 0) return null;
  return (
    <ul aria-label="Required fields" className="flex flex-wrap gap-3">
      {counts.map(({ field, missing, of }) => (
        <li key={field.key} className="rounded-lg border bg-panel px-4 py-3 text-sm">
          <div className="text-xs text-muted">{field.title} (required)</div>
          {missing === 0 ? (
            <div>All {count(of)} have it</div>
          ) : (
            <button type="button" className="font-semibold text-warn underline" onClick={() => onPick(field.key)}>
              {count(missing)} of {count(of)} missing
            </button>
          )}
        </li>
      ))}
    </ul>
  );
}

/** One level's entries, a page at a time, filtered by the engine. */
function LevelTable({ fields, filter, title }: { fields: DocsField[]; filter: Filter; title: string }) {
  const query = useInfiniteQuery({ ...docs(filter), enabled: fields.length > 0 });
  if (fields.length === 0) return null;
  const rows = loaded(query.data, (p) => p.entries);
  const matched = query.data?.pages[0]?.matched;
  return (
    <section aria-label={title}>
      <h2 className="mb-2 text-base font-semibold">
        {title} <span className="text-sm font-normal text-muted">{matched !== undefined && count(matched)}</span>
      </h2>
      <Loaded query={query}>
        {() =>
          rows.length === 0 ? (
            <p className="text-sm text-muted">None match.</p>
          ) : (
            <>
              <div className="rounded-lg border bg-panel">
                <Table>
                  <thead>
                    <tr>
                      <Th>Name</Th>
                      {fields.map((f) => (
                        <Th key={f.key}>{f.title}</Th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {rows.map((e) => (
                      <tr key={e.name}>
                        <Td className="font-medium">
                          <EntryName entry={e} />
                        </Td>
                        {fields.map((f) => (
                          <Td key={f.key}>
                            <DocValue field={f} entry={e} />
                          </Td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </Table>
              </div>
              <LoadMore query={query} shown={rows.length} of={matched} />
            </>
          )
        }
      </Loaded>
    </section>
  );
}

function EntryName({ entry }: { entry: DocsEntry }) {
  if (entry.level === "interface") {
    return (
      <Link to="/interfaces/$name" params={{ name: entry.name }}>
        {entry.name}
      </Link>
    );
  }
  return <>{entry.name}</>;
}
