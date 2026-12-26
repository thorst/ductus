import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { getRouteApi, Link, useNavigate } from "@tanstack/react-router";
import { type FormEvent, useState } from "react";
import { useCanReadPayloads } from "@/api/actions";
import type { Schemas } from "@/api/client";
import { archivedMessage, loaded, type MessageSearch, messageSearch, STATUSES } from "@/api/queries";
import { Loaded, PageHeader } from "@/components/page";
import { LoadMore } from "@/components/paged";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Table, Td, Th } from "@/components/ui/table";
import { bytes, timestamp } from "@/lib/format";

const route = getRouteApi("/app/search");

/** The API's query for a date typed in the form (local days). */
const dayStart = (day: string) => new Date(`${day}T00:00:00`).toISOString();
const dayAfter = (day: string) => {
  const d = new Date(`${day}T00:00:00`);
  d.setDate(d.getDate() + 1);
  return d.toISOString();
};

/**
 * Search (1.3.4): a key's (the MRN, for HL7) or a control id's messages, in the hot store and the
 * archive at once, newest first. Each search is in the audit log, so it runs only when asked.
 */
export function SearchPage() {
  const search = route.useSearch();
  const navigate = useNavigate({ from: "/search" });
  const allowed = useCanReadPayloads();
  const query = useInfiniteQuery({
    ...messageSearch({
      ...search,
      from: search.from ? dayStart(search.from) : undefined,
      to: search.to ? dayAfter(search.to) : undefined,
    }),
    enabled: allowed && Boolean(search.key || search.control_id),
  });
  const found = loaded(query.data, (p) => p.messages);
  const [form, setForm] = useState<Required<{ [K in keyof MessageSearch]: string }>>({
    key: search.key ?? "",
    control_id: search.control_id ?? "",
    interface: search.interface ?? "",
    status: search.status ?? "",
    from: search.from ?? "",
    to: search.to ?? "",
  });
  const set = (key: keyof typeof form) => (value: string) => setForm({ ...form, [key]: value });
  const apply = (e: FormEvent) => {
    e.preventDefault();
    const given = (v: string) => v.trim() || undefined;
    void navigate({
      search: {
        key: given(form.key),
        control_id: given(form.control_id),
        interface: given(form.interface),
        status: form.status || undefined,
        from: form.from || undefined,
        to: form.to || undefined,
      },
    });
  };
  const asked = Boolean(search.key || search.control_id);
  return (
    <>
      <PageHeader title="Search">
        A patient's messages by their key (the MRN, for HL7), or one message by its control id (MSH-10), in the last
        weeks and in the archive at once. Each search is in the audit log.
      </PageHeader>
      {!allowed ? (
        <p className="text-sm text-muted">Searching needs the payloads permission: a key is usually an MRN.</p>
      ) : (
        <>
          <form onSubmit={apply} className="mb-4 flex flex-wrap items-end gap-3" aria-label="Search messages">
            <label className="text-sm">
              <span className="block text-xs text-muted">Key (MRN)</span>
              <Input value={form.key} onChange={(e) => set("key")(e.target.value)} className="mt-1 w-44" />
            </label>
            <label className="text-sm">
              <span className="block text-xs text-muted">Control id</span>
              <Input
                value={form.control_id}
                onChange={(e) => set("control_id")(e.target.value)}
                className="mt-1 w-44"
              />
            </label>
            <label className="text-sm">
              <span className="block text-xs text-muted">Interface</span>
              <Input value={form.interface} onChange={(e) => set("interface")(e.target.value)} className="mt-1 w-40" />
            </label>
            <label className="text-sm">
              <span className="block text-xs text-muted">Status</span>
              <select
                className="mt-1 h-9 rounded-md border bg-panel px-2 text-sm"
                value={form.status}
                onChange={(e) => set("status")(e.target.value)}
              >
                <option value="">Any</option>
                {STATUSES.map((s) => (
                  <option key={s} value={s}>
                    {s}
                  </option>
                ))}
              </select>
            </label>
            <label className="text-sm">
              <span className="block text-xs text-muted">From</span>
              <Input type="date" value={form.from} onChange={(e) => set("from")(e.target.value)} className="mt-1" />
            </label>
            <label className="text-sm">
              <span className="block text-xs text-muted">Until (including)</span>
              <Input type="date" value={form.to} onChange={(e) => set("to")(e.target.value)} className="mt-1" />
            </label>
            <Button type="submit" disabled={!form.key.trim() && !form.control_id.trim()}>
              Search
            </Button>
          </form>
          {asked && (
            <Loaded query={query}>
              {() =>
                found.length === 0 ? (
                  <p className="text-sm text-muted">
                    Nothing found.
                    {search.key &&
                      " A key is found only on interfaces that set ordering.key (their messages have one); the others are found by control id."}
                  </p>
                ) : (
                  <div className="rounded-lg border bg-panel">
                    <Table aria-label="Messages found">
                      <thead>
                        <tr>
                          <Th>Received</Th>
                          <Th>Interface</Th>
                          <Th>Key</Th>
                          <Th>Control id</Th>
                          <Th>Type</Th>
                          <Th>Status</Th>
                          <Th>Where</Th>
                        </tr>
                      </thead>
                      <tbody>
                        {found.map((m) => (
                          <Row key={`${m.interface}/${m.id}`} m={m} />
                        ))}
                      </tbody>
                    </Table>
                    <div className="p-3">
                      <LoadMore query={query} shown={found.length} />
                    </div>
                  </div>
                )
              }
            </Loaded>
          )}
        </>
      )}
    </>
  );
}

/** One message found: the hot store's open its page; an archived one's payload opens here. */
function Row({ m }: { m: Schemas["FoundMessage"] }) {
  const [open, setOpen] = useState(false);
  const where = m.hot && m.archived ? "Hot store and archive" : m.hot ? "Hot store" : "Archive";
  return (
    <>
      <tr>
        <Td className="whitespace-nowrap">
          {m.hot ? (
            <Link to="/messages/$id" params={{ id: m.id }}>
              {timestamp(m.received_at)}
            </Link>
          ) : (
            timestamp(m.received_at)
          )}
        </Td>
        <Td>{m.interface}</Td>
        <Td className="font-mono">{m.ordering_key}</Td>
        <Td className="font-mono">{m.control_id}</Td>
        <Td className="font-mono">{m.message_type}</Td>
        <Td>{m.status}</Td>
        <Td className="text-sm">
          {where}
          {!m.hot && m.payload_kept && (
            <Button size="sm" variant="ghost" className="ml-2" onClick={() => setOpen(!open)}>
              {open ? "Hide" : "Show"} <span className="sr-only">message {m.id}'s payload</span>
            </Button>
          )}
          {!m.payload_kept && <span className="text-muted"> · payload no longer kept</span>}
        </Td>
      </tr>
      {open && (
        <tr>
          <Td colSpan={7}>
            <Archived m={m} />
          </Td>
        </tr>
      )}
    </>
  );
}

function Archived({ m }: { m: Schemas["FoundMessage"] }) {
  const query = useQuery(archivedMessage(m.interface, m.id, m.received_at));
  return (
    <Loaded query={query}>
      {(a) => (
        <figure>
          <figcaption className="mb-1 text-xs text-muted">
            Message {m.id} from the archive, as received ({bytes(m.size)})
          </figcaption>
          <pre className="max-h-96 overflow-auto rounded-md bg-hover p-3 text-xs">
            {a.payload.replaceAll("\r", "\n")}
          </pre>
        </figure>
      )}
    </Loaded>
  );
}
