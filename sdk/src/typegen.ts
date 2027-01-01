// Generates the editor typings for `@ductus/sdk` from the HL7 schema.
// Hovering msg.PID[3] in VS Code shows "PID-3 Patient Identifier List (CX)".

import { DATATYPES, type FieldDef, isComposite, SEGMENT_NAMES, SEGMENTS } from "./schema.ts";

function doc(text: string, indent: string): string {
  return `${indent}/** ${text.replace(/\*\//g, "*\\/")} */\n`;
}

function datatypeInterface(name: string, components: readonly FieldDef[]): string {
  let out = `  /** ${name} data type */\n  export interface ${name} extends Field {\n`;
  components.forEach(([label, type], i) => {
    out += doc(`${name}.${i + 1} ${label} (${type})`, "    ");
    out += `    ${i + 1}: string;\n`;
  });
  return out + "  }\n";
}

function segmentInterface(name: string, fields: readonly FieldDef[]): string {
  const title = SEGMENT_NAMES[name] ?? name;
  let out = `  /** ${name}: ${title} */\n  export interface ${name} extends Segment {\n`;
  fields.forEach(([label, type], i) => {
    const n = i + 1;
    const text = `${name}-${n} ${label} (${type})`;
    if (!isComposite(name, n)) {
      out += doc(text, "    ") + `    ${n}: string;\n`;
    } else {
      const t = type in DATATYPES ? type : "Field";
      out += doc(text, "    ") + `    get ${n}(): ${t};\n`;
      out += doc(text, "    ") + `    set ${n}(value: ${t} | string);\n`;
    }
  });
  return out + "  }\n";
}

const BASE = `
  /** A composite HL7 field, or one repetition of it. Index for components: \`field[1]\`. */
  export interface Field extends Iterable<Field> {
    /** Text of the (first) repetition, separators included. */
    readonly value: string;
    /** Number of repetitions. */
    readonly count: number;
    /** Repetition n (1-based). */
    rep(n: number): Field;
    /** Whole field text, all repetitions. */
    toString(): string;
    [component: number]: string;
  }

  /** One occurrence of a segment. Index for fields: \`seg[3]\`. */
  export interface Segment {
    readonly name: string;
    /** Field n as a Field, even for primitive types (for repetitions or raw access). */
    field(n: number): Field;
    toString(): string;
    [field: number]: any;
  }

  /** All segments with one name. Indexing reads the first; iterating visits each. */
  export type Segments<S extends Segment = Segment> = S & Iterable<S> & {
    /** How many of these segments the message has. */
    readonly count: number;
    readonly exists: boolean;
    /** Occurrence n (1-based). */
    rep(n: number): S;
    /** Remove every segment with this name. */
    remove(): void;
  };

  /** Signature of an interface's \`transform\` export, or a destination's own function (may be async). Return null or kill() to drop the message (for that destination). */
  export type Transform = (msg: Message, meta: Meta) => Message | string | null | Kill | Promise<Message | string | null | Kill>;
  /** About the message being processed: the second argument of \`transform\` and of each destination's function. */
  export interface Meta {
    /** The stored message's id: the same every time this message is processed (retries, restarts, each destination). Use it as a unique key or \`Idempotency-Key\` so a receiver can ignore a repeat. Unique within one engine database. */
    id: number;
    /** When the message was received (ISO 8601). */
    receivedAt: string;
    /** The destination this call prepares the message for: its name under \`destinations:\`. */
    destination: string;
    /** Routed from another interface (\`source: internal\`): the \`id\` of the message there. Absent for messages received from outside. */
    origin?: number;
  }

  /** A deliberate drop, with a reason. Create with \`kill()\`. */
  export class Kill {
    readonly reason: string;
  }
  /**
   * Drop this message: it's never delivered, and it's kept (status "filtered") with the reason for audit.
   * \`return null\` does the same without a reason.
   */
  export function kill(reason?: string): Kill;
  /** Error that sends the message to quarantine with a clear reason. */
  export class QuarantineError extends Error {}
  /** Send this message to quarantine for review: \`throw quarantine("missing MRN")\`. */
  export function quarantine(reason: string): QuarantineError;

  type Param = string | number | boolean | null;
  type Row = Record<string, unknown>;
  /** For lookups: whether an answer kept from an earlier one will do. */
  export interface CacheOptions {
    /**
     * Use an answer up to this old instead of asking again: "30s", "15m", "1h", "7d". Kept by the
     * engine for every interface that asks the same; nothing found isn't kept. Default: always ask.
     */
    cache?: string;
    /**
     * With \`cache\`: how long past that an answer may still be used when the source can't be reached
     * (the engine logs it). Default: not at all, the message waits.
     */
    stale?: string;
  }

  /** A database defined in resources.yaml. */
  export interface Database {
    /**
     * Rows as objects. Use $1, $2... placeholders on Postgres and SQL Server alike; cast in SQL if
     * needed: \`$1::int\` (Postgres), \`CAST($1 AS varchar(20))\` (SQL Server sends text as nvarchar, so
     * cast it when comparing with an indexed varchar column). \`{ cache: "1h" }\` for what changes
     * rarely.
     */
    query<T = Row>(sql: string, params?: Param[]): Promise<T[]>;
    query<T = Row>(sql: string, params: Param[], options?: CacheOptions): Promise<T[]>;
    /** The first row, or null. */
    one<T = Row>(sql: string, params?: Param[]): Promise<T | null>;
    one<T = Row>(sql: string, params: Param[], options?: CacheOptions): Promise<T | null>;
    /** Run a statement; returns rows affected. */
    execute(sql: string, params?: Param[]): Promise<number>;
  }
  /** A database defined in resources.yaml, by name. */
  export function db(name: string): Database;
  /** A variable from environments/<env>.yaml. Throws if it isn't defined. */
  export function env(name: string): string;
  /** A secret from the environment's secret store. Throws if it isn't defined. */
  export function secret(name: string): string;

  export interface FetchOptions {
    /** Default: GET, or POST when there's a body. */
    method?: string;
    headers?: Record<string, string>;
    /** A string is sent as is; anything else as JSON (with content-type application/json). */
    body?: unknown;
    /** Added to the URL's query string (values are encoded). */
    query?: Record<string, string | number | boolean>;
    /** Milliseconds; default 30000 (or the API's \`timeout\` in resources.yaml). */
    timeout?: number;
    /**
     * Default true: network errors, timeouts, 408, 429 and 5xx responses make the message wait and retry
     * (order is kept). false: those statuses come back as responses, and network errors throw ordinary errors.
     */
    retry?: boolean;
    /**
     * Use an answer up to this old instead of asking again: "30s", "15m", "1h", "7d". Kept by the
     * engine for every interface that asks the same; nothing found isn't kept. Default: always ask.
     */
    cache?: string;
    /**
     * With \`cache\`: how long past that an answer may still be used when the source can't be reached
     * (the engine logs it). Default: not at all, the message waits.
     */
    stale?: string;
  }
  /** An HTTP response. The body is already read, so \`text()\` and \`json()\` need no \`await\`. */
  export class FetchResponse {
    readonly status: number;
    /** Header names are lower-case. */
    readonly headers: Record<string, string>;
    /** Status 200-299. */
    readonly ok: boolean;
    text(): string;
    json<T = any>(): T;
  }
  /**
   * Call an HTTP API through the engine (interface code has no network of its own).
   * \`const patient = (await fetch(env("EMPI_URL") + "/patients/" + mrn)).json();\`
   */
  export function fetch(url: string, options?: FetchOptions): Promise<FetchResponse>;
  /** An HTTP API defined in resources.yaml: its base URL, credentials and timeout live there. */
  export interface Api {
    /** A request to a path under the API's URL (\`/patients/123\`). Same options as \`fetch()\`. */
    fetch(path: string, options?: FetchOptions): Promise<FetchResponse>;
    get(path: string, options?: Omit<FetchOptions, "method" | "body">): Promise<FetchResponse>;
    /** The body is sent as JSON unless it's a string. */
    post(path: string, body: unknown, options?: Omit<FetchOptions, "method" | "body">): Promise<FetchResponse>;
    put(path: string, body: unknown, options?: Omit<FetchOptions, "method" | "body">): Promise<FetchResponse>;
    delete(path: string, options?: Omit<FetchOptions, "method" | "body">): Promise<FetchResponse>;
  }
  /**
   * An HTTP API defined in resources.yaml, by name. The engine adds its URL and headers (tokens included),
   * so credentials never pass through interface code. Same retry rules as \`fetch()\`.
   * \`const patient = (await api("empi").get("/patients/" + mrn)).json();\`
   */
  export function api(name: string): Api;

  /** A mocked HTTP response; a non-string body is sent as JSON. */
  export interface MockResponse { status?: number; headers?: Record<string, string>; body?: unknown }
  /** A request your code sent, as a mock saw it (header names lower-case). For \`api()\` calls, \`api\` is its name and \`url\` the path. */
  export interface FetchCall { api?: string; url: string; method: string; headers: Record<string, string>; body: string | null; timeoutMs: number | null }
  /**
   * Stand-ins for databases, HTTP APIs, variables and secrets in tests (reset before each test).
   * Each returns the calls made, to assert on.
   */
  export const mock: {
    /** Answer \`db(name)\` calls: rows, or a function of (sql, params) returning rows (or a count for execute). */
    db(name: string, answer: Row[] | ((sql: string, params: Param[]) => Row[] | number | Promise<Row[] | number>)): { sql: string; params: Param[] }[];
    /** Answer \`fetch()\` calls: a response, or a function of the request. */
    fetch(answer: MockResponse | ((request: FetchCall) => MockResponse | Promise<MockResponse>)): FetchCall[];
    /** Answer \`api(name)\` calls: a response, or a function of the request (its \`url\` is the path). */
    api(name: string, answer: MockResponse | ((request: FetchCall) => MockResponse | Promise<MockResponse>)): FetchCall[];
    /** Values for \`env()\`. */
    env(values: Record<string, string>): void;
    /** Values for \`secret()\`. */
    secret(values: Record<string, string>): void;
  };

  /** Register a test (run with \`ductus test\`). May be async. */
  export function test(name: string, fn: () => void | Promise<void>): void;
  /** Assert on a value. HL7 fields and segments are compared by their text. */
  export function expect(actual: unknown): Expectation;
  export interface Expectation {
    readonly not: Expectation;
    toBe(expected: unknown): void;
    toEqual(expected: unknown): void;
    toBeNull(): void;
    toBeTruthy(): void;
    toContain(item: unknown): void;
    toThrow(messagePart?: string): void;
    /** For async code: \`await expect(transform(msg)).toReject("unknown MRN")\`. */
    toReject(messagePart?: string): Promise<void>;
  }
  /** Contents of a file in the interface's \`fixtures/\` folder. */
  export function fixture(name: string): string;
  /** A fixture parsed the way the engine parses this interface's input: \`transform(input("orders.csv"))\`. */
  export function input<T = any>(name: string): T;

  /** An incoming HTTP request (HTTP source in respond mode). */
  export interface HttpRequest {
    method: string;
    path: string;
    /** Route parameters: \`/patients/{mrn}\` gives \`params.mrn\`. */
    params: Record<string, string>;
    query: Record<string, string>;
    /** Header names are lower-case. */
    headers: Record<string, string>;
    /** Who called, when the source has \`auth\`: the name in \`auth.keys\`, or the token's \`caller_claim\` (\`sub\` by default); \`how\` says which. \`null\` without \`auth\`. */
    caller?: { name: string; how: "key" | "jwt" } | null;
    /** Raw body text. */
    text: string;
    /** Body parsed by the interface's \`format\`. */
    readonly body: any;
  }
  /** What a schedule source's \`transform\` receives. Times are ISO 8601, server local time. */
  export interface ScheduledRun {
    /** When this run was due, on the schedule's clock with its offset (\`2026-11-22T06:00:00-06:00\`): its \`timezone\`, else ductus.yaml's, else the server's. \`new Date(run.due)\` reads it. */
    due: string;
    /** When the previous run was due, in the same form (null on the first run): use it to pick up what changed since. */
    previous: string | null;
  }
  /** A full HTTP response. Create with \`response()\` or \`html()\`. */
  export class HttpResponse {
    status: number;
    body: unknown;
    headers: Record<string, string>;
  }
  /** A response with explicit status/headers; non-string bodies are serialized by the output format. */
  export function response(init: { status?: number; body?: unknown; headers?: Record<string, string> }): HttpResponse;
  /** An HTML page. */
  export function html(body: string, status?: number): HttpResponse;

  /** Parse raw HL7 text: the message, to read and change (\`msg.PID[3][1]\`). */
  export function parseHl7(raw: string): Message;
  /** A CSV record keyed by column name. */
  export type CsvRecord = Record<string, string>;
  /** Parse CSV (RFC 4180). With a header (default), records are objects keyed by column name. */
  export function parseCsv(text: string, options?: { delimiter?: string; header?: true }): CsvRecord[];
  export function parseCsv(text: string, options: { delimiter?: string; header: false }): string[][];
  /** Write CSV. Objects get a header row; arrays are written as-is. */
  export function toCsv(records: readonly (CsvRecord | readonly unknown[])[], options?: { delimiter?: string; header?: boolean }): string;
  export interface FixedField { name: string; start: number; width: number; align?: "left" | "right"; pad?: string }
  export interface FixedLayout { fields: FixedField[]; trim?: boolean }
  /** Parse fixed-length lines into records keyed by field name (start is 0-based here). */
  export function parseFixed(text: string, layout: FixedLayout): CsvRecord[];
  /** Write records as fixed-length lines; long values are cut to their field width. */
  export function toFixed(records: readonly Record<string, unknown>[], layout: FixedLayout): string;
  /** How names in XML paths match: \`local\` by the name without its prefix (\`Patient\` matches \`<hl7:Patient>\`), \`qualified\` exactly. */
  export type XmlNames = "local" | "qualified";
  /** Parse an XML document into its root element. \`names\`: how paths match its names (default \`local\`). */
  export function parseXml(text: string, options?: { names?: XmlNames }): XmlElement;
  /**
   * An XML element. Paths are relative to it: \`doc.get("Patient/MRN")\`, \`"Item[2]/Qty"\`, \`"@id"\`,
   * \`"id[@root=2.16.840.1]/@extension"\` (filters: \`[@attr=value]\`, \`[Child=value]\`, \`|\` between
   * alternatives). Names match by local name unless the interface says \`names: qualified\`.
   */
  export class XmlElement {
    constructor(name: string, attributes?: Record<string, string>, children?: (XmlElement | string)[]);
    name: string;
    attributes: Record<string, string>;
    children: (XmlElement | string)[];
    /** How names in paths match (from \`parseXml\`). */
    names: XmlNames;
    /** Text directly inside this element; setting it replaces the content. */
    text: string;
    elements(name?: string): XmlElement[];
    element(name: string): XmlElement | undefined;
    /** The element at a path (filters allowed), or undefined. */
    find(path: string): XmlElement | undefined;
    /** Text at a path (or attribute with a final \`@name\`), as keys read it. Missing reads as "". */
    get(path: string): string;
    /** Set text (or \`@attribute\`) at a path of names and positions, creating missing elements. */
    set(path: string, value: string): void;
    add(name: string, text?: string, attributes?: Record<string, string>): XmlElement;
    remove(name: string): void;
    toString(): string;
  }
  /** A fixture parsed as an HL7 message. */
  export function hl7(name: string): Message;
  /**
   * The value at a path in a decoded message, as text ("" when missing), with the paths
   * \`ordering.key\` and \`dedupe.keys\` take, so a key read here is the one the engine orders by:
   * \`getPath(msg, "PID-3[.5=MR].1")\`, \`getPath(doc, "id[@root=1.2.3]/@extension")\`,
   * \`getPath(patient, "identifier[system=urn:oid:1.2.3].value")\` (JSON). An invalid path throws.
   */
  export function getPath(message: unknown, path: string): string;
`;

/** Full contents of the generated `ductus-sdk.d.ts`. */
export function generateTypes(): string {
  let out = "// Generated by `ductus types`. Do not edit.\n";
  out += `declare module "@ductus/sdk" {\n${BASE}\n`;

  for (const [name, components] of Object.entries(DATATYPES)) out += datatypeInterface(name, components);
  out += "\n";
  for (const [name, fields] of Object.entries(SEGMENTS)) out += segmentInterface(name, fields);

  out += "\n  /** A parsed HL7 message. Segments by name (msg.PID), plus helpers. */\n  export interface Message {\n";
  for (const name of Object.keys(SEGMENTS)) {
    out += doc(`${name}: ${SEGMENT_NAMES[name] ?? name}`, "    ") + `    readonly ${name}: Segments<${name}>;\n`;
  }
  out += `    /** Custom Z-segments. */
    readonly [segment: \`Z\${string}\`]: Segments;
    /**
     * Value at an HL7 path, as \`ordering.key\` reads it: "PID-3.1" (first repetition), "PID-3[2].1",
     * "PID-3[.5=MR].1" (the repetition whose component 5 is MR), "PID-3[.5=MR|.4=HOSP].1"
     * (alternatives in order), "PID-3.4.1" (a subcomponent). Missing reads as "".
     */
    get(path: string): string;
    /** Set the value at a field or component path like "PID-5" or "PID-5.1". */
    set(path: string, value: string): void;
    /** Append a segment. Field values are raw HL7, index 0 = field 1. */
    add(name: string, fields?: readonly string[]): Segment;
    /** Insert a segment after the last segment named \`after\`. */
    insertAfter(after: string, name: string, fields?: readonly string[]): Segment;
    /** Remove every segment with this name. */
    remove(name: string): void;
    /** Segment names in order, e.g. ["MSH", "EVN", "PID"]. */
    readonly segmentNames: string[];
    /** The message as HL7 text. */
    toString(): string;
  }
}

/**
 * Lines for the engine's log, each with the place it was written from: text as is, objects as
 * one line of JSON, values joined with spaces. The environment's \`console:\` decides which reach
 * the log (default \`info\`: all but debug); \`ductus test\` shows every line under its test.
 * A line in code runs for every message: in prod, use it to look into something, then remove it.
 */
interface Console {
  /** At info. */
  log(...data: unknown[]): void;
  /** At info. */
  info(...data: unknown[]): void;
  /** At debug: only where the environment says \`console: debug\`. */
  debug(...data: unknown[]): void;
  /** At debug, as \`debug\`. */
  trace(...data: unknown[]): void;
  /** At warn. */
  warn(...data: unknown[]): void;
  /** At warn (the engine's own errors are ERROR). */
  error(...data: unknown[]): void;
  /** One value, at info. */
  dir(value: unknown): void;
  /** One value as JSON, at info. */
  table(value: unknown): void;
  /** "Assertion failed" and the rest, at warn, when \`condition\` is falsy. */
  assert(condition?: unknown, ...data: unknown[]): void;
}
declare var console: Console;
`;
  return out;
}
