import { useQuery } from "@tanstack/react-query";
import { CircleAlert, CircleCheck, CircleMinus, CircleX, Download, Play } from "lucide-react";
import { useState, type FormEvent } from "react";
import { readFixture, tryMessage, useCanReadPayloads } from "@/api/actions";
import { ApiError, type Schemas } from "@/api/client";
import { fixtures } from "@/api/queries";
import { Button } from "@/components/ui/button";
import { Card, CardBody, CardHeader, CardTitle } from "@/components/ui/card";
import { fromEditable, isHl7, toEditable } from "@/lib/hl7";
import { fixtureName, fixtureTest } from "@/lib/try-test";
import { cn } from "@/lib/utils";

/**
 * The playground (1.1.5): a message through the interface's code as this engine runs it, every destination, sending
 * nothing. Pasted, one of its fixtures, or a stored message (`message`, from **Try with today's code** on its page,
 * with what each destination did then). **Save as fixture** downloads the message and a test asserting what it did.
 */
export function TryPanel({ i, message }: { i: Schemas["InterfaceDetail"]; message?: number }) {
  const canRead = useCanReadPayloads();
  const list = useQuery({ ...fixtures(i.name), enabled: canRead });
  const [text, setText] = useState("");
  const [stored, setStored] = useState<number | undefined>(message);
  const [destination, setDestination] = useState("");
  const [answer, setAnswer] = useState<Schemas["TryAnswer"] | null>(null);
  const [tried, setTried] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!canRead) {
    return (
      <p className="text-sm text-muted">
        Trying a message needs the <code>payloads</code> permission: its answers carry what the code looks up. Ask an
        admin for it.
      </p>
    );
  }
  const pick = async (file: string) => {
    if (!file) return;
    setError(null);
    try {
      setText(toEditable(await readFixture(i.name, file)));
      setStored(undefined);
    } catch (err) {
      setError(err instanceof ApiError ? err.message : "The engine didn't answer.");
    }
  };
  const run = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const payload = stored === undefined ? fromEditable(text, isHl7(text)) : undefined;
      const result = await tryMessage(i.name, {
        payload,
        message: stored,
        destination: destination || undefined,
      });
      setAnswer(result);
      setTried(payload ?? "");
    } catch (err) {
      setError(err instanceof ApiError ? err.message : "The engine didn't answer.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-6">
      <Card>
        <CardHeader>
          <CardTitle>Try a message</CardTitle>
          <span className="text-xs text-muted">through the code this engine runs; nothing is sent</span>
        </CardHeader>
        <CardBody>
          <form onSubmit={run} className="space-y-4">
            {stored !== undefined ? (
              <p className="text-sm">
                Message <span className="font-mono">{stored}</span> as stored, with what each destination did then.{" "}
                <button type="button" className="underline" onClick={() => setStored(undefined)}>
                  Paste one instead
                </button>
              </p>
            ) : (
              <>
                <div className="flex flex-wrap items-end gap-3 text-sm">
                  {(list.data?.fixtures.length ?? 0) > 0 && (
                    <label className="block">
                      <span className="text-muted">Start from a fixture</span>
                      <select
                        className="mt-1 block rounded-md border bg-bg px-2 py-1.5"
                        defaultValue=""
                        onChange={(e) => void pick(e.target.value)}
                      >
                        <option value="">Choose…</option>
                        {list.data?.fixtures.map((f) => (
                          <option key={f} value={f}>
                            {f}
                          </option>
                        ))}
                      </select>
                    </label>
                  )}
                </div>
                <label className="block text-sm">
                  <span className="text-muted">Message (HL7: one segment per line)</span>
                  <textarea
                    value={text}
                    onChange={(e) => setText(e.target.value)}
                    spellCheck={false}
                    rows={Math.min(20, Math.max(8, text.split("\n").length + 1))}
                    className="mt-1 w-full rounded-md border bg-bg p-3 font-mono text-xs focus-visible:border-accent"
                  />
                </label>
              </>
            )}
            <div className="flex flex-wrap items-end justify-between gap-3">
              <label className="block text-sm">
                <span className="text-muted">Destinations</span>
                <select
                  className="mt-1 block rounded-md border bg-bg px-2 py-1.5"
                  value={destination}
                  onChange={(e) => setDestination(e.target.value)}
                >
                  <option value="">Every destination</option>
                  {i.destinations.map((d) => (
                    <option key={d.name} value={d.name}>
                      Only {d.name}
                    </option>
                  ))}
                </select>
              </label>
              <Button type="submit" disabled={busy || (stored === undefined && !text.trim())}>
                <Play aria-hidden />
                {busy ? "Running…" : "Run"}
              </Button>
            </div>
            <p className="text-xs text-muted">
              Lookups are made (today&rsquo;s data); writes and other APIs aren&rsquo;t. It runs on the engine, one try
              at a time, and is in the audit log.
            </p>
            {error && (
              <p role="alert" className="rounded-md border border-bad/40 bg-bad/10 p-3 text-sm text-bad">
                {error}
              </p>
            )}
          </form>
        </CardBody>
      </Card>
      {answer && <Answer answer={answer} payload={tried} running={i.code?.version} />}
    </div>
  );
}

const DECISION = {
  sent: { label: "Sent", Icon: CircleCheck, tone: "text-ok" },
  filtered: { label: "Filtered", Icon: CircleMinus, tone: "text-muted" },
  quarantined: { label: "Quarantined", Icon: CircleX, tone: "text-bad" },
  not_decided: { label: "Not decided", Icon: CircleAlert, tone: "text-warn" },
} as const;

/** What each destination would do, and Save as fixture. */
function Answer({
  answer,
  payload,
  running,
}: {
  answer: Schemas["TryAnswer"];
  payload: string;
  /** The code version the engine runs for the interface. */
  running?: string;
}) {
  const [test, setTest] = useState<string | null>(null);
  const save = () => {
    const name = fixtureName(answer.format);
    const url = URL.createObjectURL(new Blob([payload], { type: "text/plain" }));
    const a = document.createElement("a");
    a.href = url;
    a.download = name;
    a.click();
    URL.revokeObjectURL(url);
    setTest(fixtureTest(answer, name));
  };
  return (
    <section aria-label="What it would do" className="space-y-4">
      <p className="text-sm text-muted">
        {answer.message !== undefined && answer.message !== null
          ? `Message ${answer.message}, received ${new Date(answer.received_at).toLocaleString()}`
          : "Received now"}
        {answer.code_version && (
          <>
            , through code version <span className="font-mono">{answer.code_version}</span>
          </>
        )}
        {answer.waited_ms > 0 && `, after ${answer.waited_ms} ms waiting for another try`}. Nothing was sent.
      </p>
      {running && answer.code_version && running !== answer.code_version && (
        <p role="alert" className="rounded-md border border-warn/40 bg-warn/10 p-3 text-sm">
          The project folder&rsquo;s files changed since the engine loaded them: this ran them as they are now (code
          version <span className="font-mono">{answer.code_version}</span>), what a reload would run; the engine still
          runs <span className="font-mono">{running}</span>.
        </p>
      )}
      {answer.without_resources && (
        <p role="alert" className="rounded-md border border-warn/40 bg-warn/10 p-3 text-sm">
          Ran without databases and APIs: {answer.without_resources}
        </p>
      )}
      {answer.loading && <Console text={answer.loading} label="While its code loaded" />}
      <div className="grid items-start gap-4 xl:grid-cols-2">
        {answer.destinations.map((d) => {
          const shown = DECISION[d.decision as keyof typeof DECISION] ?? DECISION.not_decided;
          return (
            <Card key={d.destination} aria-label={`${d.destination}: ${shown.label}`}>
              <CardHeader>
                <CardTitle>{d.destination}</CardTitle>
                <span className={cn("flex items-center gap-1 text-sm font-medium", shown.tone)}>
                  <shown.Icon aria-hidden className="size-4" />
                  {shown.label}
                </span>
              </CardHeader>
              <CardBody className="space-y-2 text-sm">
                {d.reason && <p>{d.reason}</p>}
                {d.output !== undefined && d.output !== null && (
                  <pre className="max-h-72 overflow-auto rounded-md border bg-bg p-2 font-mono text-xs whitespace-pre-wrap">
                    {toEditable(d.output)}
                  </pre>
                )}
                {d.looked_up && <p className="text-xs text-muted">It looked something up: today&rsquo;s data.</p>}
                {d.console && <Console text={d.console} label="console" />}
                {d.then && (
                  <p className="text-xs text-muted">
                    Then: {d.then.status}
                    {d.then.error && ` (${d.then.error})`}
                    {d.then.output !== undefined &&
                      d.then.output !== null &&
                      (d.then.output === d.output ? ", the same output" : ", another output")}
                    {d.then.code_version &&
                      d.then.code_version !== answer.code_version &&
                      `, decided by code version ${d.then.code_version}`}
                  </p>
                )}
              </CardBody>
            </Card>
          );
        })}
      </div>
      {payload && (
        <Card>
          <CardHeader>
            <CardTitle>Keep it as a test</CardTitle>
            <Button size="sm" variant="outline" onClick={save}>
              <Download aria-hidden />
              Save as fixture
            </Button>
          </CardHeader>
          <CardBody className="space-y-2 text-sm">
            <p className="text-muted">
              Downloads the message for the interface&rsquo;s <code>fixtures/</code> folder, and writes a test below for
              its <code>.test.ts</code> that expects what it just did. <strong>Never commit a real patient</strong>:
              replace names, identifiers and dates with made-up ones first (and in the test&rsquo;s expected output).
            </p>
            {test && (
              <pre
                aria-label="The test"
                className="max-h-96 overflow-auto rounded-md border bg-bg p-2 font-mono text-xs whitespace-pre"
              >
                {test}
              </pre>
            )}
          </CardBody>
        </Card>
      )}
    </section>
  );
}

function Console({ text, label }: { text: string; label: string }) {
  return (
    <div>
      <p className="text-xs text-muted">{label}</p>
      <pre className="max-h-40 overflow-auto font-mono text-xs whitespace-pre-wrap">{text}</pre>
    </div>
  );
}
