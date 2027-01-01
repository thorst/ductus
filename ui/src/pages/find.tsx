import { useInfiniteQuery, type InfiniteData, type UseInfiniteQueryResult } from "@tanstack/react-query";
import { getRouteApi, Link, useNavigate } from "@tanstack/react-router";
import { Search } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { Schemas } from "@/api/client";
import { find, FIND_GROUPS, loaded, type FindGroup } from "@/api/queries";
import { AssetLink } from "@/components/asset-link";
import { Loaded, PageHeader } from "@/components/page";
import { LoadMore } from "@/components/paged";
import { Card, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { count } from "@/lib/format";
import { useDebounced } from "@/lib/use-debounced";

const route = getRouteApi("/app/find");

/**
 * Everything the project says with some words in it (1.4.2), as `ductus find` answers it: names for
 * anyone; settings, variables, secrets' names and code for operators and admins. Never a message.
 */
export function FindPage() {
  const { q, group } = route.useSearch();
  const navigate = useNavigate({ from: "/find" });
  const [text, setText] = useState(q ?? "");
  const box = useRef<HTMLInputElement>(null);
  // Whoever opens this page came to type (once: a link to what was found keeps its focus after).
  useEffect(() => box.current?.focus(), []);
  const words = useDebounced(text.trim());
  const query = useInfiniteQuery(find({ q: words, group }));
  const go = (q: string, group?: FindGroup) => void navigate({ search: { q: q || undefined, group }, replace: true });
  return (
    <>
      <PageHeader title="Find">
        Interfaces, destinations, assets, owners, applications and vendors by name, and what settings and code say. To
        find a message, use <Link to="/search">Search</Link>.
      </PageHeader>
      <div role="search" className="relative mb-4 w-full max-w-xl">
        <Search aria-hidden className="pointer-events-none absolute top-2.5 left-3 size-4 text-muted" />
        <Input
          ref={box}
          id="find"
          type="search"
          aria-label="Find"
          placeholder="A name, host, port, table, field…"
          className="pl-9"
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            go(e.target.value.trim(), group);
          }}
        />
      </div>
      {words ? (
        <Loaded query={query}>
          {() => <Results query={query} words={words} group={group} onGroup={(g) => go(words, g)} />}
        </Loaded>
      ) : (
        <p className="text-sm text-muted">
          Every word has to be there, in any order; capitals don&apos;t matter. <kbd>Ctrl</kbd>+<kbd>K</kbd> opens this
          from any page.
        </p>
      )}
    </>
  );
}

function Results({
  query,
  words,
  group,
  onGroup,
}: {
  query: UseInfiniteQueryResult<InfiniteData<Schemas["FindPage"]>>;
  words: string;
  group?: FindGroup;
  onGroup: (group?: FindGroup) => void;
}) {
  const first = query.data?.pages[0];
  if (!first) return null;
  const rows = loaded(query.data, (p) => p.found);
  const groups = first.groups.filter((g) => !group || g.group === group);
  return (
    <div className="space-y-4">
      <p role="status" className="text-sm text-muted">
        {first.matched === 0 ? `Nothing has “${words}” in it.` : `${count(first.matched)} found.`}
        {!first.files && " Settings, variables, secrets and code weren't searched: that takes an operator or an admin."}
        {first.skipped.length > 0 && ` Not searched, because they couldn't be read: ${first.skipped.join(", ")}.`}
      </p>
      {group && (
        <button type="button" className="text-sm text-accent underline" onClick={() => onGroup()}>
          Back to everything found
        </button>
      )}
      {groups.map((g) => {
        const of = rows.filter((r) => r.group === g.group);
        const label = FIND_GROUPS[g.group as FindGroup];
        return (
          <Card key={g.group} aria-label={label}>
            <CardHeader>
              <CardTitle>
                {label} <span className="font-normal text-muted">({count(g.matched)})</span>
              </CardTitle>
              {!group && g.matched > of.length && (
                <button
                  type="button"
                  className="text-sm text-accent underline"
                  onClick={() => onGroup(g.group as FindGroup)}
                >
                  Show all {count(g.matched)}
                  <span className="sr-only"> {label.toLowerCase()}</span>
                </button>
              )}
            </CardHeader>
            <ul className="divide-y">
              {of.map((r, n) => (
                <li key={n} className="px-4 py-2 text-sm">
                  <Row found={r} />
                </li>
              ))}
            </ul>
          </Card>
        );
      })}
      {group && <LoadMore query={query} shown={rows.length} of={first.matched} />}
    </div>
  );
}

function Row({ found: r }: { found: Schemas["Found"] }) {
  if (r.file) {
    return (
      <>
        <div className="flex flex-wrap items-baseline gap-x-3">
          <span className="text-xs text-muted wrap-anywhere">
            {r.file}:{r.line}
          </span>
          {r.interface && <InterfaceLink name={r.interface} className="text-xs" />}
        </div>
        {r.detail ? (
          <code className="block text-xs wrap-anywhere">{r.detail}</code>
        ) : (
          <span className="font-medium wrap-anywhere">{r.name}</span>
        )}
      </>
    );
  }
  return (
    <div className="flex flex-wrap items-baseline gap-x-3">
      <Name found={r} />
      {r.group === "destination" && r.interface && <span className="text-muted">of {r.interface}</span>}
      {r.detail && <span className="text-muted wrap-anywhere">{r.detail}</span>}
    </div>
  );
}

function InterfaceLink({ name, label, className }: { name: string; label?: string; className?: string }) {
  return (
    <Link to="/interfaces/$name" params={{ name }} className={className}>
      {label ?? name}
    </Link>
  );
}

/** What was found, linked to the page about it. */
function Name({ found: r }: { found: Schemas["Found"] }) {
  const look = "font-medium wrap-anywhere";
  if (r.asset) return <AssetLink kind={r.asset} name={r.name} className={look} />;
  if (r.interface) return <InterfaceLink name={r.interface} label={r.name} className={look} />;
  switch (r.group) {
    case "owner":
      return (
        <Link to="/owners" search={{ q: r.name }} className={look}>
          {r.name}
        </Link>
      );
    case "application":
      return (
        <Link to="/impact" search={{ application: r.name }} className={look}>
          {r.name}
        </Link>
      );
    case "vendor":
      return (
        <Link to="/impact" search={{ vendor: r.name }} className={look}>
          {r.name}
        </Link>
      );
    default:
      return <span className={look}>{r.name}</span>;
  }
}
