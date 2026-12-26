import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import type { Schemas } from "@/api/client";
import { storage } from "@/api/queries";
import { Loaded, PageHeader } from "@/components/page";
import { Card, CardBody, CardHeader, CardTitle } from "@/components/ui/card";
import { Table, Td, Th } from "@/components/ui/table";
import { bytes, count } from "@/lib/format";

/** "1,204/day, 3.1 MB/day". */
const perDay = (p: Schemas["PerDay"]) =>
  `${p.messages > 0 && p.messages < 10 ? p.messages.toFixed(1) : count(Math.round(p.messages))}/day, ${bytes(Math.round(p.bytes))}/day`;
/** "312, 820 KB": so far today, not an average. */
const soFar = (p: Schemas["PerDay"]) => `${count(p.messages)}, ${bytes(p.bytes)}`;

/**
 * Storage analytics (1.3.5): what each interface stores, by message type, and where the hot
 * store and each archive are heading at the current rate. From counts the engine keeps as it
 * stores and the database's catalog, so it's cheap to open.
 */
export function StoragePage() {
  const query = useQuery(storage);
  return (
    <>
      <PageHeader title="Storage">
        What each interface stores a day, by message type, as it arrived; the hot store on disk and where it settles at
        the last 7 days&apos; rate; each archive now and in 30, 90 and 365 days. Counted as the engine stores, so
        nothing is scanned to show it.
      </PageHeader>
      <Loaded query={query}>
        {(r) => (
          <div className="space-y-6">
            <p className="text-sm text-muted">
              {r.counted_since
                ? `Counted since ${r.counted_since}; averages use the whole days since then, today not included.`
                : "Nothing counted yet: counts start when this version first stores a message."}
            </p>
            <HotStore hot={r.hot_store} />
            <Interfaces interfaces={r.interfaces} />
            {r.archives.length > 0 && <Archives archives={r.archives} />}
          </div>
        )}
      </Loaded>
    </>
  );
}

function HotStore({ hot }: { hot: Schemas["HotStore"] }) {
  return (
    <Card aria-label="Hot store">
      <CardHeader>
        <CardTitle>Hot store</CardTitle>
      </CardHeader>
      <CardBody className="text-sm">
        <p>
          {bytes(hot.bytes_on_disk)} on disk
          {hot.ratio != null && `, ${hot.ratio.toFixed(1)}× what it holds as received`}. At the last 7 days&apos; rate
          it settles at {bytes(hot.steady_bytes)}
          {hot.ratio == null && " as received (more on disk)"} once every interface holds its{" "}
          <Link to="/retention">retention</Link>&apos;s days.
        </p>
        {hot.ratio == null && hot.ratio_from && (
          <p className="mt-2 text-xs text-muted">
            What a message takes on disk is known from {hot.ratio_from}, once every interface&apos;s retention has been
            counted: until then the hot store also holds messages stored before counting began.
          </p>
        )}
      </CardBody>
    </Card>
  );
}

function Interfaces({ interfaces }: { interfaces: Schemas["InterfaceStorage"][] }) {
  return (
    <Card aria-label="By interface">
      <CardHeader>
        <CardTitle>By interface</CardTitle>
        <span className="text-xs text-muted">and by message type (MSH-9), the most bytes first</span>
      </CardHeader>
      {interfaces.length === 0 ? (
        <CardBody>
          <p className="text-sm">Nothing stored in the last 28 days.</p>
        </CardBody>
      ) : (
        <Table aria-label="Storage by interface">
          <thead>
            <tr>
              <Th>Interface or type</Th>
              <Th className="text-right">Today so far</Th>
              <Th className="text-right">Last 7 days</Th>
              <Th className="text-right">Last 28 days</Th>
              <Th className="text-right">Kept</Th>
              <Th className="text-right">Hot store at this rate</Th>
            </tr>
          </thead>
          <tbody>
            {interfaces.flatMap((i) => [
              <tr key={i.name}>
                <Td>
                  <Link to="/interfaces/$name" params={{ name: i.name }} className="font-medium underline">
                    {i.name}
                  </Link>
                </Td>
                <Td className="text-right tabular-nums">{soFar(i.today)}</Td>
                <Td className="text-right tabular-nums">{perDay(i.last_7_days)}</Td>
                <Td className="text-right tabular-nums">{perDay(i.last_28_days)}</Td>
                <Td className="text-right tabular-nums">
                  {i.retention_days != null ? `${i.retention_days} days` : ""}
                </Td>
                <Td className="text-right tabular-nums">{bytes(i.hot_steady_bytes)}</Td>
              </tr>,
              ...i.types.map((t) => (
                <tr key={`${i.name} ${t.message_type}`}>
                  <Td className="pl-8 font-mono text-xs">{t.message_type || "(not HL7 v2)"}</Td>
                  <Td className="text-right tabular-nums">{soFar(t.today)}</Td>
                  <Td className="text-right tabular-nums">{perDay(t.last_7_days)}</Td>
                  <Td className="text-right tabular-nums">{perDay(t.last_28_days)}</Td>
                  <Td />
                  <Td />
                </tr>
              )),
            ])}
          </tbody>
        </Table>
      )}
    </Card>
  );
}

function Archives({ archives }: { archives: Schemas["ArchiveStorage"][] }) {
  return (
    <Card aria-label="Archives">
      <CardHeader>
        <CardTitle>Archives</CardTitle>
        <span className="text-xs text-muted">compressed as each compresses now; a payload window caps its size</span>
      </CardHeader>
      <Table>
        <thead>
          <tr>
            <Th>Interface</Th>
            <Th className="text-right">Stored</Th>
            <Th className="text-right">A day</Th>
            <Th className="text-right">In 30 days</Th>
            <Th className="text-right">In 90 days</Th>
            <Th className="text-right">In a year</Th>
            <Th>Payloads kept</Th>
          </tr>
        </thead>
        <tbody>
          {archives.map((a) => (
            <tr key={a.interface}>
              <Td>{a.interface}</Td>
              <Td className="text-right tabular-nums">
                {bytes(a.stored_bytes)} <span className="text-xs text-muted">({bytes(a.raw_bytes)} as received)</span>
              </Td>
              <Td className="text-right tabular-nums">{bytes(Math.round(a.stored_per_day))}</Td>
              <Td className="text-right tabular-nums">{bytes(a.in_30_days)}</Td>
              <Td className="text-right tabular-nums">{bytes(a.in_90_days)}</Td>
              <Td className="text-right tabular-nums">{bytes(a.in_365_days)}</Td>
              <Td>{a.payload_days != null ? `${count(a.payload_days)} days` : "forever"}</Td>
            </tr>
          ))}
        </tbody>
      </Table>
    </Card>
  );
}
