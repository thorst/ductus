# Testing with fixtures

`ductus test` runs every interface's `*.test.ts` files inside the real engine's JavaScript
runtime, with the SDK the engine uses, and no database, network or running engine. Tests are how
you know a mapping does what the receiver's spec says before a message reaches them, and how the
next person changing it knows they didn't break it.

```text
$ ductus test
adt-in
  ✓ billing gets admissions and discharges only (3ms)
  ✓ the lab gets visits, with its own patient class and no Z segments (1ms)
  ✓ the lab doesn't get patient updates (A31) (0ms)
  ✓ test patients are dropped with a reason (0ms)
  ✓ an unknown patient class is quarantined, not guessed (1ms)
adt-to-billing
  ✓ an admission becomes an encounter, with the attending's NPI (2ms)
  ✓ the NPI is looked up once an hour, not once a message (2ms)
  ✓ a provider the database doesn't know is quarantined (0ms)
…
28 passed, 0 failed
```

It exits 1 when a test fails, so it belongs in the checks every change goes through (a pull
request's CI, a script before deploying), next to `ductus validate --env prod`, which type-checks
the code and checks the configuration against that environment.

Tests say the code is right; how fast it is, and what limits it, is
[`ductus bench interface`](load-testing.md)'s: the same code on its fixtures in a loop, its
lookups mocked at a set latency.

**In VS Code**, the [Ductus extension](vscode.md) shows the same tests in the Test Explorer, runs
or debugs one test, an interface or all of them from there or from the ▷ beside each `test(...)`,
and puts a failure on its `expect` line with the expected and actual values side by side.

| Option | Runs |
|---|---|
| `--interface adt-in` | one interface's tests; again for more (`--interface adt-in --interface lab-out`). A name that isn't an interface of the project exits 1, naming those there are |
| `--filter "A31"` | the tests whose name contains the text, in every interface (or the one `--interface` names); case matters. A filter that matches nothing exits 1, so a typo in a CI script can't pass by running nothing ([nuance](../nuances/transforms.md#a-test-filter-matches-part-of-a-name-level-1)) |
| `--test "the lab doesn't get patient updates (A31)"` | the test with that name exactly (case matters), in every interface (or those `--interface` names); again for another. Where `--filter` takes every name containing the text, this takes one: what an editor's "run this test" uses. A name no test has exits 1 ("no test is named `…`"). With `--filter` too, a test must match both |
| `--timeout 30s` | every test, each allowed to run this long without pausing before it's stopped as a runaway and fails (default `5s`). Raise it for a test meant to take long, or on a CI machine busy with other jobs; lower it (`500ms`) so a looping test fails sooner. The interface's own `timeout` is the engine's limit and doesn't apply here ([nuance](../nuances/debugging.md#a-runaway-test-fails-and-the-tests-after-it-start-with-fresh-module-state-level-2)) |
| `--list` | nothing: it lists the tests with where each is, and takes `--interface`, `--filter` and `--test` too |
| `--json` | the same, as JSON Lines for an editor or CI ([below](#for-editors-and-ci-json)) |

```text
$ ductus test --list --filter billing
adt-in
  billing gets admissions and discharges only  (interfaces/adt-in/billing.test.ts:4:1)
remits-in
  the CSV the billing office gets  (interfaces/remits-in/remits.test.ts:21:1)

2 test(s)
```

## When a test fails

A failed test says where it is, where it failed and why. Here a mapping's expected patient class
was mistyped as `I`:

```text
$ ductus test --interface adt-in
adt-in
  ✓ billing gets admissions and discharges only (2ms)
  ✗ the lab gets visits, with its own patient class and no Z segments  (interfaces/adt-in/lab.test.ts:4:1)
      expected "I", got "IN"
      at interfaces/adt-in/lab.test.ts:6:28
  ✓ the lab doesn't get patient updates (A31) (0ms)
  ✓ test patients are dropped with a reason (0ms)
  ✓ an unknown patient class is quarantined, not guessed (0ms)

4 passed, 1 failed
```

- **The test's place** follows its name: `lab.test.ts:4:1` is the `test(...)` call. An interface's test files run in path order (`billing.test.ts`, then `lab.test.ts`).
- **A failed `expect`** gives both values and the line and column of the `expect` that failed
  (`6:28`: the `toBe` on line 6), also after an `await`. A failed `toReject` points at the
  `await` of it.
- **An error thrown by the code under test** (not an `expect`) shows its stack trace on your
  `.ts` lines, with the file and line it was thrown from at the end of its first line:
  `Error: no PID (interfaces/adt/route.ts:5:11)`, then `at transform (interfaces/adt/route.ts:5:11)`
  and the test's line that called it. The SDK's and the engine's own frames are left out. The
  engine quarantines a message with the same first line, so the Quarantine page says where too
  ([nuance](../nuances/transforms.md#a-thrown-errors-reason-says-where-it-was-thrown-level-1)).

## When a test runs away

A test that never finishes (an endless loop in the code it runs) or that fills the script heap
is stopped and fails under its own name; the rest of the run goes on. Here someone rewrote the
Z-segment removal in `interfaces/adt-in/lab.ts` as a loop,
`while (i < msg.segmentNames.length) { … }`, and forgot the `i++`:

```text
$ ductus test --interface adt-in
adt-in
  ✓ billing gets admissions and discharges only (1ms)
  ✗ the lab gets visits, with its own patient class and no Z segments  (interfaces/adt-in/lab.test.ts:4:1)
      stopped: the script ran longer than its 5s timeout without pausing (endless loop?)
  ✓ the lab doesn't get patient updates (A31) (0ms)
  ✓ test patients are dropped with a reason (1ms)
  ✓ an unknown patient class is quarantined, not guessed (0ms)

4 passed, 1 failed
```

The other three lab tests pass because they return (or throw) before the loop. A test that
fills the heap reads the same way, with its own reason:

```text
  ✗ fills the heap  (interfaces/census-in/heap.test.ts:7:1)
      stopped: the script used up the 512 MB script heap
```

- **Each test has its own limit**, 5 seconds by default: the run above took 5.1 s, nearly all
  of it the runaway's wait. `--timeout 500ms` makes a looping test fail sooner while you look
  for it; `--timeout 30s` is for a test meant to take long. The heap's limit is the engine's
  512 MB and isn't a setting.
- **The tests after it start over.** Stopping the runaway also stops whatever it was in the
  middle of, so the interface's test files are loaded again for the tests that follow: a value a
  module keeps between tests (a counter, a cache) starts from what loading sets. Keep each test
  independent and this never shows
  ([nuance](../nuances/debugging.md#a-runaway-test-fails-and-the-tests-after-it-start-with-fresh-module-state-level-2)).
- **Under a debugger** (`--inspect`) the tests after a runaway are reported not run instead
  (`notRun` in [`--json`](#ductus-test---json)): the debugger was attached to the runtime that
  was stopped. Run them again without it, or fix the loop first.
- **Other interfaces' tests are never affected**: each interface's tests run on their own.
- **To find the loop**, run just that test under a debugger and pause it:
  `ductus test --test "the lab gets visits, with its own patient class and no Z segments" --inspect`
  ([debugging](debugging.md)). In the engine, the same loop is stopped after the interface's own
  `timeout` ([nuance](../nuances/runaway.md#timeout-counts-time-without-pausing-not-total-time-level-2)).

## Seeing what the code did: `console`

`console.log` in a test, or in the code it runs, is the quick way to see a value. Each line is
shown under the test that wrote it, whether it passed or failed, marked `│` so it reads apart
from `ductus test`'s own text, and before the failure it led to:

```text
$ ductus test
adt-in
  ✓ the lab gets the visit (2ms)
      │ class I for visit V9001
      │ sent {"segments":["MSH","PV1"]}
  ✗ a visit without a class is still sent  (interfaces/adt-in/lab.test.ts:12:1)
      │ class  for visit V9001
      │ no patient class 41
      expected "IN", got ""
      at interfaces/adt-in/lab.test.ts:15:45

1 passed, 1 failed
```

- **Every level is shown** (`log`, `info`, `debug`, `warn`, `error`), whatever the environment's
  [`console:`](../configure/environments.md#console-lines-from-your-code) says: that setting is
  for the engine's log.
- **Values**: text as is, numbers and `null` as written, objects and arrays as one line of JSON,
  an error as its stack, an HL7 message as its text; values are joined with a space. `%s`-style
  placeholders aren't filled in.
- **Lines written while the test files load** (at the top of a file, outside any function) are
  shown first, under `while loading`. A line a test's promise writes after the test ended (one
  it didn't `await`) lands under the next test
  ([nuance](../nuances/transforms.md#console-in-tests-each-line-under-the-test-that-wrote-it-level-1)).
- **Remove them when you're done**: in the engine, a `console.log` in the code runs for every
  message, and `ductus validate` warns about it for environments that would log it.
- **To stop the code and look** instead (every variable, step by step), run the test under a
  debugger: [debugging](debugging.md).

## A test

```ts
// interfaces/adt-in/lab.test.ts, in part
test("the lab gets visits, with its own patient class and no Z segments", () => {
  const out = transform(hl7("a01.hl7")) as Message;
  expect(out.get("PV1-2")).toBe("IN");
  expect(out.get("MSH-5")).toBe("LAB");
  expect(out.segmentNames).toEqual(["MSH", "EVN", "PID", "PV1"]);
});
```

- **A test file sits next to the code** (`lab.test.ts` beside `lab.ts`), imports the functions
  it tests, and registers tests with `test(name, fn)`. The name is a sentence saying what should
  happen: it's what a failing run prints.
- **An interface's tests run one at a time**, in the order written; an `async` test is awaited.
  Different interfaces' tests run at the same time, each interface in a runtime of its own, and
  are told in the interfaces' order: about 4 s for a thousand interfaces on four cores
  ([nuance](../nuances/transforms.md#interfaces-tests-run-at-the-same-time-level-2)).
- **Name what the receiver cares about**: a test per rule in the spec ("the lab doesn't get
  A31s"), not one per function.

## Fixtures: real messages, without the patient

A test's messages are files in the interface's `fixtures/` folder:

| Read with | Gives |
|---|---|
| `fixture("a01.hl7")` | the file's text |
| `hl7("a01.hl7")` | the file parsed as an HL7 message |
| `input("order.xml")` | the file parsed **the way the engine parses this interface's input** (its `format`), ready to pass to `transform` |

- **Start from real messages.** Take a few of each kind the sender sends (each event type, the
  odd ones: a merge, a result with 40 OBX, a name with an apostrophe) from the sender's test
  system or a message the engine has stored. Two shortcuts save one: the console's **Try** tab
  (**Save as fixture** also writes a test that expects what the code just did:
  [the Try tab](debugging.md#save-as-fixture-keep-it-as-a-test)) and, in VS Code, **Ductus: Save
  as fixture** ([VS Code](vscode.md#save-as-fixture)). Both save the message as it is: make the
  patient up before committing it.
- **Never commit a real patient.** Fixtures live in Git, read by everyone with the repository.
  Replace names, MRNs, dates of birth, addresses and identifiers with made-up ones before saving
  the file; keep the structure (how many repetitions, which fields are empty, the sender's
  quirks), which is what the test needs.
- **`ductus validate` reads them too**: it reads the interface's `ordering.key` and `dedupe.keys`
  from each fixture as the engine would, and warns when a key is empty in every one (DUC207: the
  path doesn't match the sender's messages). Fixtures in another format, such as a test's
  expected output, are left out
  ([nuance](../nuances/ordering.md#an-empty-ordering-key-is-a-lane-of-its-own-level-2)).
- **Fixtures can be read only inside a test**, not when the test file loads: put
  `hl7("a01.hl7")` inside `test(...)`, or in a function the test calls
  ([nuance](../nuances/transforms.md#fixtures-can-be-read-only-inside-a-test-level-1)).
- **With `split: records`**, `input()` gives the fixture's **first** record, as the engine gives
  `transform` one record per message. For a file of several rows, parse it yourself and pick:
  `parseCsv(fixture("census_20261031.csv"))[1]`
  ([nuance](../nuances/transforms.md#with-split-records-input-gives-a-fixtures-first-record-level-2)).
- **Change a fixture in the test** for a variation instead of keeping a file per case:

```ts
// interfaces/adt-in/lab.test.ts, in part
test("an unknown patient class is quarantined, not guessed", () => {
  const msg = hl7("a01.hl7");
  msg.set("PV1-2", "X");
  expect(() => transform(msg)).toThrow('unknown patient class "X"');
});
```

## Checking results

| Assertion | Passes when |
|---|---|
| `expect(x).toBe(y)` | `x` is `y` (the same value: strings, numbers, `true`) |
| `expect(x).toEqual(y)` | `x` and `y` have the same contents (objects and arrays, deeply) |
| `expect(x).toBeNull()` | `x` is `null`: the destination filters the message |
| `expect(x).toBeTruthy()` | `x` is anything but `null`, `undefined`, `false`, `0` or `""` |
| `expect(x).toContain(y)` | a string contains `y`, or an array has it |
| `expect(() => f()).toThrow("text")` | calling it throws an error whose message contains the text: a quarantine |
| `await expect(promise).toReject("text")` | the same for `async` code |
| `expect(x).not.toBe(y)` | any of the above, reversed |

An HL7 field passed to `expect` is compared by its text, so `expect(msg.PID[5]).toBe("SMITH^ANNA^M")`
works.

### Compare the whole result

For a mapping, compare the whole output with `toEqual`, not a field or two: a row added to the
mapping, or a field that's suddenly empty, then fails the test.

```ts
// interfaces/adt-to-billing/billing.test.ts, in part
test("an admission becomes an encounter, with the attending's NPI", async () => {
  const calls = mock.db("provider_db", () => [{ npi: "1093817465" }]);
  const out = await transform(hl7("a01.hl7"), meta);
  expect(out).toEqual({
    patient: { mrn: "123456", family: "SMITH", given: "ANNA", birthDate: "19800214" },
    visit: { number: "V9001", unit: "4W", admitted: "20261031083000-0500" },
    event: "admit",
    attendingNpi: "1093817465",
    sourceMessage: 41,
  });
  expect(calls[0].params).toEqual(["1234"]);
});
```

### Filters, kills and quarantines

- **Filtered**: `expect(transform(hl7("a31.hl7"))).toBeNull()`.
- **Killed with a reason**: the result is a `Kill`; check its reason:

```ts
// interfaces/adt-in/lab.test.ts, in part
test("test patients are dropped with a reason", () => {
  const out = transform(hl7("test-patient.hl7"));
  expect(out instanceof Kill && out.reason).toBe("test patient");
});
```

- **Quarantined**: `toThrow` (or `toReject` for async code) with part of the reason, as above.
  Test every quarantine you wrote: it's the behaviour someone relies on at 3 a.m.

### `meta`

A function that reads `meta` gets one from the test: a plain object with the fields it uses.

```ts
// interfaces/adt-to-billing/billing.test.ts, in part
const meta: Meta = { id: 41, receivedAt: "2026-10-31T13:30:00Z", destination: "billing", origin: 7 };
```

## Mocks: databases, APIs, variables and secrets

Tests never reach a real database or API. A call your test didn't mock fails with what to add
("db("provider_db") is not mocked in this test: add mock.db("provider_db", (sql, params) =>
[/* rows */])"), so a test can't quietly depend on a system being up.

| Mock | Answers | Returns |
|---|---|---|
| `mock.db("name", rows)` or `mock.db("name", (sql, params) => rows)` | `db("name").query/one/execute` (`execute` takes a number, or rows' count) | the calls made: `{ sql, params }` |
| `mock.api("name", { status, body })` or a function of the request | `api("name")` calls; the request's `url` is the path | the requests made |
| `mock.fetch({ status, body })` or a function | `fetch()` calls | the requests made |
| `mock.env({ NAME: "value" })` | `env("NAME")` | |
| `mock.secret({ NAME: "value" })` | `secret("NAME")` | |

- **Mocks last one test**: each test starts with none, so tests don't depend on each other's.
  What your own code keeps (a module-level cache) does last, as it would in the engine: the
  caching test above uses a provider id no other test uses.
- **Check what was asked**, not only what came back: `calls[0].params` is the MRN your code
  sent; `calls.length` shows a lookup made once, not per message.
- **Answer like the real system**, including its failures: a 404, an empty result, the odd shape
  it sends for a merged patient.

```ts
// interfaces/adt-to-billing/empi.test.ts, in part
test("an MRN the EMPI doesn't know is quarantined", async () => {
  mock.api("empi", { status: 404 });
  await expect(enterpriseId("999")).toReject("the EMPI doesn't know MRN 999");
});
```

A mocked temporary failure (a 503) makes your code's call throw the same temporary error the
engine would wait on and retry; tests usually check the answers your code decides on instead.

## For editors and CI: JSON

`ductus test --json` and `ductus validate --json` give tools what the text gives people: an
editor puts a failure or a problem at its line, a CI system annotates the pull request. Both keep
their shape across versions: fields and codes are only ever added, never renamed, removed or reused,
so a tool should ignore fields it doesn't know
([nuance](../nuances/transforms.md#the---json-outputs-only-ever-gain-fields-level-3)).

### `ductus test --json`

JSON Lines: one object per line, one line per test written the moment that test ends (an editor
can show each result as it comes), and a summary last. Interfaces' tests run at the same time, so
their lines interleave; each names its interface, and an interface's own lines keep its tests'
order ([nuance](../nuances/transforms.md#interfaces-tests-run-at-the-same-time-level-2)). The exit
code is the same as without `--json`.

```text
$ ductus test --interface adt-in --filter "visits" --json
{"type":"test","interface":"adt-in","name":"the lab gets visits, with its own patient class and no Z segments","file":"interfaces/adt-in/lab.test.ts","line":4,"column":1,"error":"expected \"I\", got \"IN\"","failure":{"file":"interfaces/adt-in/lab.test.ts","line":6,"column":28},"expected":"\"I\"","actual":"\"IN\"","ok":false,"ms":2}
{"type":"summary","passed":0,"failed":1,"ms":40}
```

The tests above that log ([`console`](#seeing-what-the-code-did-console)) carry what they wrote:

```text
$ ductus test --json
{"type":"test","interface":"adt-in","name":"the lab gets the visit","file":"interfaces/adt-in/lab.test.ts","line":6,"column":1,"output":"class I for visit V9001\nsent {\"segments\":[\"MSH\",\"PV1\"]}\n","ok":true,"ms":2}
{"type":"test","interface":"adt-in","name":"a visit without a class is still sent","file":"interfaces/adt-in/lab.test.ts","line":12,"column":1,"output":"class  for visit V9001\nno patient class 41\n","error":"expected \"IN\", got \"\"","failure":{"file":"interfaces/adt-in/lab.test.ts","line":15,"column":45},"expected":"\"IN\"","actual":"\"\"","ok":false,"ms":3}
{"type":"summary","passed":1,"failed":1,"ms":38}
```

| Field | On | What it is |
|---|---|---|
| `type` | every line | `test`, `output` (what an interface's test files wrote to `console` while loading, before its first test line), `load` (an interface whose test files didn't load: `interface`, `error` and `output`) or `summary` |
| `interface` | `test`, `output`, `load` | the interface the test file belongs to |
| `output` | `test`, `output`, `load`, when something was written | the `console` lines, each ending in `\n`; absent when nothing was written. Nothing else reaches stdout or stderr with `--json` |
| `name` | `test` | the name given to `test(...)` |
| `file`, `line`, `column` | `test` | where the `test(...)` call is: the file relative to the project, with `/`; line and column from 1, on the `.ts` as written |
| `ok`, `ms` | `test`, when run | whether it passed, and how long it took |
| `notRun` | `test`, when it didn't run | why: a test before it [ran away](#when-a-test-runs-away) under `--inspect`. Such a line has no `ok` or `ms` |
| `error` | a failed `test`, `load` | what failed: an `expect`'s message, or a thrown error's stack as the text output shows it |
| `failure` | a failed `test` | `{ file, line, column }` of where it failed: the `expect`, or the first frame of a thrown error in project code (which may be in the code under test) |
| `expected`, `actual` | a failed `toBe`, `toEqual` or `toBeNull` | both values as text, objects and arrays as indented JSON, for a side-by-side view |
| `passed`, `failed`, `ms` | `summary` | the counts (a `load` line counts as one failed) and the run's time |
| `notRun` | `summary`, when a test didn't run | how many didn't |
| `tests` | `summary` with `--list` | how many tests were listed |

With `--list`, test lines have no `ok`, `ms` or failure: nothing ran.

```text
$ ductus test --list --interface adt-in --json
{"type":"test","interface":"adt-in","name":"billing gets admissions and discharges only","file":"interfaces/adt-in/billing.test.ts","line":4,"column":1}
{"type":"test","interface":"adt-in","name":"the lab gets visits, with its own patient class and no Z segments","file":"interfaces/adt-in/lab.test.ts","line":4,"column":1}
{"type":"test","interface":"adt-in","name":"the lab doesn't get patient updates (A31)","file":"interfaces/adt-in/lab.test.ts","line":11,"column":1}
{"type":"test","interface":"adt-in","name":"test patients are dropped with a reason","file":"interfaces/adt-in/lab.test.ts","line":15,"column":1}
{"type":"test","interface":"adt-in","name":"an unknown patient class is quarantined, not guessed","file":"interfaces/adt-in/lab.test.ts","line":20,"column":1}
{"type":"summary","tests":5}
```

### `ductus validate --json`

One JSON document, after every check has run (validate takes about 0.3–0.6 s on a project of a few
interfaces, and about 4 s at a thousand on four cores, most of it loading every interface's code;
TypeScript's type check, about 0.2 s there, runs beside the loading). The text output is unchanged without
`--json`. Here `adt-in`'s port was mistyped as 66610 and the secrets weren't set:

```text
$ ductus validate --json
{
  "environment": "dev",
  "valid": false,
  "errors": 2,
  "warnings": 1,
  "findings": [
    {
      "severity": "error",
      "code": "DUC111",
      "source": "ductus",
      "message": "resources: in ./resources.yaml: missing in environment `dev`: secret:BILLING_TOKEN, secret:EMPI_TOKEN, secret:FHIR_TOKEN, secret:PROVIDER_DB_PASSWORD",
      "file": "resources.yaml",
      "line": 12,
      "column": 39,
      "end_line": 12,
      "end_column": 62
    },
    {
      "severity": "error",
      "code": "DUC122",
      "source": "ductus",
      "message": "adt-in: in ./interfaces/adt-in/interface.yaml: invalid value: integer `66610`, expected u16",
      "file": "interfaces/adt-in/interface.yaml",
      "line": 6,
      "column": 19,
      "end_line": 6,
      "end_column": 23,
      "interface": "adt-in"
    },
    {
      "severity": "warning",
      "code": "DUC204",
      "source": "ductus",
      "message": "adt-to-billing: has `source: internal` but no interface routes to it (`destinations: { adt-to-billing: { interface: adt-to-billing } }`)",
      "file": "interfaces/adt-to-billing/interface.yaml",
      "line": 6,
      "column": 1,
      "end_line": 6,
      "end_column": 7,
      "interface": "adt-to-billing",
      "hint": "route to it from another interface: `destinations: { adt-to-billing: { interface: adt-to-billing } }`"
    },
    {
      "severity": "note",
      "code": "DUC390",
      "source": "ductus",
      "message": "not checked against a database (set DUCTUS_DATABASE_URL): lane changes, retention changes",
      "hint": "set DUCTUS_DATABASE_URL (or --database-url)"
    }
  ],
  "uses": [
    {
      "interface": "adt-to-billing",
      "destination": "billing",
      "function": "transform",
      "yaml": {
        "file": "interfaces/adt-to-billing/interface.yaml",
        "line": 12,
        "column": 13,
        "end_line": 12,
        "end_column": 23
      },
      "code": {
        "file": "interfaces/adt-to-billing/billing.ts",
        "line": 16,
        "column": 23
      }
    },
    {
      "interface": "census-in",
      "destination": "ehr",
      "function": "transform",
      "yaml": {
        "file": "interfaces/census-in/interface.yaml",
        "line": 11,
        "column": 52,
        "end_line": 11,
        "end_column": 61
      },
      "code": {
        "file": "interfaces/census-in/census.ts",
        "line": 4,
        "column": 17
      }
    },
    {
      "interface": "orders-xml",
      "destination": "supplier",
      "function": "transform",
      "yaml": {
        "file": "interfaces/orders-xml/interface.yaml",
        "line": 9,
        "column": 57,
        "end_line": 9,
        "end_column": 66
      },
      "code": {
        "file": "interfaces/orders-xml/orders.ts",
        "line": 4,
        "column": 17
      }
    },
    {
      "interface": "remits-in",
      "destination": "billing-office",
      "function": "transform",
      "yaml": {
        "file": "interfaces/remits-in/interface.yaml",
        "line": 10,
        "column": 63,
        "end_line": 10,
        "end_column": 72
      },
      "code": {
        "file": "interfaces/remits-in/remits.ts",
        "line": 14,
        "column": 17
      }
    },
    {
      "interface": "results-to-fhir",
      "destination": "fhir",
      "function": "transform",
      "yaml": {
        "file": "interfaces/results-to-fhir/interface.yaml",
        "line": 13,
        "column": 13,
        "end_line": 13,
        "end_column": 23
      },
      "code": {
        "file": "interfaces/results-to-fhir/to-fhir.ts",
        "line": 9,
        "column": 17
      }
    }
  ]
}
```

(`adt-to-billing` gets the warning because `adt-in`, which routes to it, didn't load; for the same
reason `adt-in`'s destinations aren't among the `uses`.)

| Field | What it is |
|---|---|
| `environment`, `valid`, `errors`, `warnings` | the environment checked; whether the project is valid (no errors: exit 0); the counts |
| `severity` | `error` (makes the project invalid), `warning`, or `note` (what wasn't checked) |
| `code` | stable: `DUC…` for Ductus's checks, `DX1`–`DX5` for its checks of your code, `TS…` for TypeScript's errors; every one is in the [reference](../reference/validate.md) |
| `source` | `typescript` for TypeScript's own errors, `ductus` for the rest: an editor that already runs TypeScript (VS Code does) shows only `ductus` ones to avoid showing errors twice |
| `message` | what the text output prints for it, without the ✗ or ⚠ |
| `file` | relative to the project, with `/`; absent for findings about no one file (the database) |
| `line`, `column`, `end_line`, `end_column` | from 1, columns counted in characters: the key in YAML (`port`), the code in TypeScript, the `${...}` that has no value, or where the YAML parser stopped. Absent when the file doesn't have even the first part of the key (a missing `about:`) ([nuance](../nuances/transforms.md#a-places-precision-in-validate---json-depends-on-the-file-level-2)) |
| `interface` | the interface it's about |
| `hint` | what to do, when the message says (already part of `message`) |

**`uses`** lists each function the engine calls, with where interface.yaml names it and where its
code declares it: what an editor needs to go from `transform: toBilling` to the function and back
([VS Code](vscode.md#the-code-and-interfaceyaml-together) does both). One per destination that
runs code, and one for an HTTP interface in `respond` mode; interfaces whose interface.yaml
doesn't load have none. The text output has none of it.

| Field | What it is |
|---|---|
| `interface`, `destination` | who runs it; no `destination` for an interface in `respond` mode |
| `function` | its name, as the engine calls it (`toBilling`, or `transform` when interface.yaml names none) |
| `yaml` | where interface.yaml names it, as `file`, `line`, `column`, `end_line`, `end_column`: the `transform:` value, else the destination's `script:` value, else the destination's name (it runs `transform` from the interface's `script`); in `respond` mode, the interface's `script:` value |
| `code` | where it's declared, as `file`, `line`, `column` (its name): followed through a re-export (`export { toBilling } from "../shared/billing.ts"`) to the shared file. Absent when the file doesn't export it (`DUC125` in `findings` says so) |

## Beyond unit tests

- **`ductus validate`** type-checks every interface and checks its configuration and resources
  for one environment: run it for each environment you deploy to.
- **`ductus try`** runs one message (a file, a fixture, or one the engine stored) through the
  interface's code and says what each destination would do with it now, sending nothing
  ([debugging](debugging.md#one-message-ductus-try)).
- **`ductus replay`** runs a real period's stored messages through a changed version of the code
  and compares every destination's output with what the installed version sent, before you
  deploy: the test against real traffic that fixtures can't be
  ([replay](../operate/resend.md#replay-a-period-before-a-change)).
- **`ductus gen` and `ductus sink`** send synthetic ADT and receive it, to try a whole project on
  your laptop with `ductus dev` ([first interface](../first-interface.md)).
