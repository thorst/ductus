# Nuances: writing transforms

What could surprise you here, why it is so, and what to do. Each entry has a level, 1 (day one) to 5 (expert): the [index](index.md) lists them all by level.

## Missing fields read as "" and never throw (level 1)
- **What:** `msg.PID[30][1]` on a message without it is `""`. This avoids null checks everywhere, but a typo in a position also quietly gives `""`.
- **What to do:** test with real sample messages (`ductus test`) and assert on the fields you map.

## A segment without a definition reads every field as a field (level 2)
- **What:** for the segments the SDK defines ([the list](../write/formats.md#hl7-v2)), a simple field reads as a string (`msg.IN1[8]` is `"GRP-42"`) and a composite one as a field you index into (`msg.IN1[4][1]`). For any other segment (Z segments, and standard ones not in the list yet, like RGS or UB2) the engine can't tell which is which, so every field reads as a field: `msg.ZPV[2] === "X"` is false, because it compares a field with a string; `msg.ZPV[2].value === "X"`, `String(msg.ZPV[2])` or `msg.get("ZPV-2")` give its text. Writing works the same for both, except that a whole field set on a segment without a definition is taken as HL7 (`^` separates components) where a simple field's text would have its separators escaped.
- **Why:** whether a field has components is in the standard's definition, not in the message: `ABC` could be a code or the first component of a coded entry. A field read as a field always works (`[1]` is its text when it has no components); a string can't be indexed into.
- **When it changes:** an upgrade that defines more segments turns their simple fields from fields into strings. Code that read them with `.value` or `[1]` then reads `undefined` or one character of the text. 0.7.8 defined PD1, PV2, ROL, IN1, IN2, GT1, PR1, FT1, TQ1, SPM, TXA, SCH, AIS, AIG, AIL, AIP, RXO, RXE, RXR, RXA, MFI and MFE; the release notes list any added later.
- **What to do:** read a segment's text with `msg.get("SEG-n")` where you don't want to care: it gives text whatever the definition. After an upgrade, `ductus test` and `ductus validate` (the type checker knows the new types) show code that relied on the old reading.

## `return null` filters; throwing quarantines (level 1)
- **What:** `null` → filtered (kept for audit, never delivered); `kill("reason")` → filtered with a reason; a thrown error or `quarantine("reason")` → quarantined for a person to look at.

## XML names match whatever their prefix (level 2)
- **What:** in XML paths (`doc.get`, `find`, `set`, `elements`, `remove`, and keys in interface.yaml), `Patient` matches `<Patient>`, `<hl7:Patient>` and `<v3:Patient>`, and `@type` matches `xsi:type`: names compare without their namespace prefix, on both sides (a prefix written in a path is ignored too). Namespace declarations (`xmlns`, `xmlns:hl7`) are never attributes a path reads. `el.name` and the XML written out keep the prefixes as they were.
- **Why:** a prefix is the sender's shorthand, not part of the meaning, and senders change them (an upgrade, a different library); paths written with them broke on that, silently reading `""`.
- **What to do:** nothing, usually. Where one document uses the same local name for two different things under two namespaces (an `id` in the document's namespace and an `sdtc:id` extension), tell them apart with a filter on what differs (`id[@root=…]`), or set `format: { xml: { names: qualified } }` so names match exactly, prefixes included (`parseXml(text, { names: "qualified" })` in code).

## XML nested deeper than 256 elements isn't read (level 3)
- **What:** `parseXml` (and an XML message the engine parses for your code) throws `invalid XML at position …: elements nested deeper than 256`, and the message is quarantined with it; intake's key reader treats such a document as not XML (its keys read empty). Real documents nest a few dozen deep at most (a CDA is under 20).
- **Why:** a sender's document of a million `<a>` inside each other would otherwise have the parser recurse a million times. In intake that once overflowed the engine's stack and stopped it (security finding F2); in code it would end in a stack error. A limit both readers share keeps them agreeing on what a document is.
- **What to do:** nothing for real documents. One that really nests deeper (unheard of) can be read as `format: text` and parsed by hand.

## Imports used only for their side effects are removed (level 2)
- **What:** TypeScript drops `import { x } from "./m.ts"` if `x` is never used, so code that runs when `m.ts` loads won't run.
- **What to do:** write `import "./m.ts";` when you need a module only for what it does on load.

## Copy what you change, not the whole thing through JSON (level 2)
- **What:** `JSON.parse(JSON.stringify(x))` builds the whole object twice, as text and again as objects, for every message. It also changes what it copies: dates become strings, `undefined` and functions disappear, a `Map` becomes `{}`.
- **What to do:** you rarely need a copy: each destination's function already gets the message as received (see [Each destination runs its own function on the original message](destinations.md#each-destination-runs-its-own-function-on-the-original-message-level-2)), so change it in place. For an object from `db()` or `fetch()`, copy only what you change: `{ ...row, name: row.name.trim() }`.

## One query for many values, not one query per value (level 3)
- **What:** each `db()` call is a round trip to the database and a step from your code into the engine and back. A lookup inside a loop (one query per OBX, per row of a file) adds one round trip per item, and the transform waits for each in turn.
- **What to do:** collect the values first and ask once. An array parameter arrives in Postgres as `jsonb`: `db("lab").query("SELECT code, name FROM tests WHERE code IN (SELECT jsonb_array_elements_text($1))", [codes])`, then look the answers up in a `Map`. Lookups that don't depend on each other can also run together (see [In respond mode, calls run one after another unless you await them together](monitoring.md#in-respond-mode-calls-run-one-after-another-unless-you-await-them-together-level-2)).

## Short-lived objects are cheap; what you keep is what costs (level 4)
- **What:** the JavaScript engine (V8) frees memory by itself, in two ways. Objects made while handling one message and dropped at the end are collected often and quickly. Objects still referenced later (a module-level array or `Map` that keeps growing, results kept "for next time") move to a second area that is collected less often, with longer pauses that delay every interface on that thread, and they count toward `isolates.heap_mb` until the engine restarts.
- **Why:** this is how V8 works, as Java's and .NET's collectors do. Rust code in the engine has no collector; only your TypeScript does.
- **What to do:** make what you need inside the transform and let it go. Don't avoid creating objects to "save memory": per-message garbage is the cheap kind. Keep anything that outlives a message bounded (see [Module-level caches live until the engine restarts](shared-pool.md#module-level-caches-live-until-the-engine-restarts-level-2)).
- **How much:** measured on an HL7 transform that reads two fields and adds a segment, run 400,000 times (`what_keeps_does_per_hour` in the engine's tests). Made only garbage: about 230 MB allocated per 50,000 messages, all of it collected in the quick way, and not one full collection. The same transform also keeping one `Map` entry per message (a 40-character key and a number) kept about 90 bytes a message. At 10 messages a second that is about 3 MB an hour and 75 MB a day, so the default `isolates.heap_mb: 512` fills in about a week. Then the engine stops the interface that was running when memory ran out, and its messages wait (see [A runaway message is quarantined; three in a row stop the interface](runaway.md#a-runaway-message-is-quarantined-three-in-a-row-stop-the-interface-level-2)). In the shared pool that may not be the one that filled the heap (see [The heap limit is shared by everything in an isolate](runaway.md#the-heap-limit-is-shared-by-everything-in-an-isolate-level-4)). The warning below names the thread hours before that.
- **Where to see it:** the interface's page in the web UI, under **Memory**, shows each thread its code runs on, for example "pool-2: 14.2 MB of 512.0 MB, keeps 3.1 MB". "Keeps" is the second area right after the last full collection: what code holds on to. V8 runs a full collection only when that area has about doubled since the last one (the leak above ran them at 5.7, 11.8 and 22.3 MB, hours apart), so "keeps" moves in steps and stands still in between. Code that keeps nothing may never run one: "keeps" then isn't shown.
- **When the engine says so:** when "keeps" has risen at each of a thread's last three full collections, over at least 3 hours of steady traffic, by at least 1 MB and 10% in all, the page adds ", rising" to that thread and a warning under it: "The heap kept after each full collection rose from 5.7 MB to 22.3 MB over 5 hours of steady traffic: this code may keep something per message; look for a module-level array or Map that gains an entry per message." `ductus status` prints the same line under the interface (`! memory`), and the engine's log says it once per thread. It goes away at a full collection that doesn't rise, at a deploy to that thread, and at a restart. It isn't stored, so a restart starts the watch over (the heap starts empty too). Before 3 hours, while traffic ramps up or down, and for rises under 1 MB, nothing is said: a fresh isolate fills up in its first minutes, and work in flight grows with traffic.
- **In the shared pool:** the numbers are the thread's, so every interface on it counts. The page says "shared with N other interfaces", and the warning says the cause may be their code or this one's. Give a suspect interface `isolation: dedicated` to see its own. The same numbers are in `GET /interfaces/{name}` (`isolates`, with `rising`, and `memory` for the sentence), `GET /engine` and `/metrics` (`ductus_heap_old_live_bytes`).

## Loops over thousands of items: give objects one shape (level 4)
- **What:** V8 makes property access fast by remembering how objects of the same shape (the same properties, added in the same order) are laid out. Objects built in different ways, or with properties added later or `delete`d, take a slower path at the places that read them.
- **When it matters:** only in code that touches many objects per message: a file of 10,000 rows, a result with hundreds of OBX. A message's handful of objects never notices.
- **What to do:** build such objects in one place with every property, in the same order (`{ mrn, name, dob }` with `""` for missing ones), and set a property to `""` or `undefined` rather than `delete`.

## Fixtures can be read only inside a test (level 1)
- **What:** `fixture()`, `hl7()` and `input()` work inside `test(...)` (or a function a test calls), not at the top of a test file: `ductus test` hands the interface's fixtures over after the test files have loaded. Read at the top, they fail with "fixture "x" read when the test file loads: fixtures can be read only inside a test".
- **What to do:** read fixtures in each test, or write a small function (`const row = (n) => parseCsv(fixture("census.csv"))[n]`) and call it from the tests.

## With `split: records`, `input()` gives a fixture's first record (level 2)
- **What:** on an interface whose file source has `split: records`, the engine gives `transform` one record per message, and `input("file.csv")` in a test does the same: it parses the fixture as the interface's format and returns its **first** record, not the list. A test that indexes `input(...)[1]` gets `undefined`.
- **What to do:** keep one record per fixture file, or parse a file of several yourself and pick one: `parseCsv(fixture("census_20261031.csv"))[1]` (`parseFixed` for fixed-width).

## A thrown error's reason says where it was thrown (level 1)
- **What:** an error your code throws (a `TypeError` from a field that isn't there, a failed `JSON.parse`, your own `throw new Error(...)`) quarantines the message with its text and, at the end of the first line, the file and line it was thrown from, on your `.ts` as written: `transform failed: Error: no PID (interfaces/adt/route.ts:6:11)`. Below it is the stack, with paths relative to the project and without the SDK's or the engine's own frames. `ductus test` shows a thrown error the same way.
- **Why:** the first line is what lists show (the Quarantine page, alerts, the log), so it says where to look without opening the stack.
- **When it's different:** a deliberate `quarantine("reason")` keeps just your reason, with no place: it's written for the person reading it. Messages quarantined before 0.7.1 have the place only in their stack (with the server's full paths). `ductus replay` compares reasons without the place, so code that moved, or a record from before 0.7.1, isn't a different decision.
- **What to do:** open the file at that line. For every case you can foresee, prefer `quarantine("…")` with the value that's wrong.

## A test filter matches part of a name (level 1)
- **What:** `ductus test --filter "A31"` runs every test whose name contains `A31`, exactly as written (case matters), in every interface unless `--interface` names one. `--filter visits` also runs "the lab gets visits" and "visits are merged". A filter that matches no test exits 1 ("no test's name contains `…`").
- **Why:** a CI step with a mistyped filter would otherwise pass by running nothing.
- **What to do:** give tests names with the words you'll filter by; `ductus test --list --filter TEXT` shows what a filter runs, without running it. To run one test and no other, give its whole name to `--test "its name"` (exact, case matters; again for another); a name no test has exits 1 too ("no test is named `…`").

## A place's precision in `validate --json` depends on the file (level 2)
- **What:** each finding's line and column point at the key or code it's about, as precisely as the file allows. A YAML syntax error is where the parser stopped, which is often after the mistake (a missing `}` is noticed at the next line). A setting that isn't written points at the nearest part that is (a missing `about.to` at `about`), or at no line when not even that is there (no `about:` at all: the file only). A value refused inside a destination points at its key (`port: 70000`). Findings about no single file (the database's lanes) have no file.
- **What to do:** read the message with the place: it names the setting.

## The `--json` outputs only ever gain fields (level 3)
- **What:** the shape of `ductus test --json` and `ductus validate --json`, and validate's codes, hold across versions: a later version may add fields, `type`s of line and codes, but never renames, removes or reuses one.
- **What to do:** in a tool that reads them, ignore fields and line types you don't know, and treat an unknown code by its `severity`.

## A `console` line in code is written for every message (level 2)
- **What:** `console.log` (and `info`, `warn`, `error`, `debug`) in an interface's code writes a line to the engine's log each time it runs: for every message, on every destination whose function calls it. One `console.log` a message measured 75–81 µs on one thread (the realistic transform it was added to took 82–83 µs: about twice the CPU) and 86 bytes of log, so a feed of 100 messages a second adds 8 ms of CPU a second and 740 MB of log a day. journald keeps at most 10,000 lines per 30 s from one service by default (`RateLimitBurst` in journald.conf): above ~330 lines a second it drops lines for the rest of the 30 s, **the engine's own warnings and errors included**, and says only that it suppressed some. A line can also carry patient data (`console.log(msg)`), which the log keeps under its own rules, not the message store's.
- **Why it's written at all:** to look into something in production for a while (what a field really holds, which branch a message takes) without a new build. Each environment's `console:` decides which levels its log takes, so code doesn't have to ask where it runs.
- **When it's different:** an environment whose `console:` keeps a line out (`warn` drops `console.log`, `off` everything) doesn't format it: the cost left is working out its values (2.6–4.6 µs for two field reads). `ductus test` shows every line under its test whatever the setting. Lines outside every function run once, when the module loads at each start.
- **What to do:** write `console: debug` in development and test environments and `console: warn` in production (`ductus init` does). To look into something in production, set `console: info`, deploy, look, then set it back: `ductus validate --env prod` warns (`DUC206`) about every call it would log until then. Log ids and decisions (`msg.MSH[10]`, the branch taken), never the message. What someone needs to find later about a message belongs in its quarantine or kill reason, which is stored with it.

## `console` in tests: each line under the test that wrote it (level 1)
- **What:** under `ductus test`, `console` lines (every level) are kept per test and shown under it, marked `│`, before its failure if it failed; `--json` puts them in the test's `output` field and nothing else reaches stdout or stderr. Lines written while the test files load (outside any function) come first, as `while loading` (an `output` line in `--json`).
- **When it's different:** a line written by a promise the test didn't `await`, after the test finished, lands under the next test (or nowhere, after the last): tests run one after another in one isolate.
- **What to do:** `await` what a test starts. To see a value once, log it in the test and read it under the test's name.

## Interfaces' tests run at the same time (level 2)
- **What:** `ductus test` runs several interfaces' tests at once, one per CPU, each interface in a runtime of its own; an interface's own tests still run one after another, in the order written. The text output is the same as one at a time: interfaces in their order, each test under its interface. `--json` lines are written as each test ends, so interfaces' lines interleave (each names its interface; the summary is last). `ductus validate` loads every interface's code the same way, on half the CPUs, while the type check runs beside it.
- **Why:** each interface used to wait for the one before it: about 25 ms each, so 25 s apiece for `test` and `validate` at a thousand interfaces. Measured at 1,001 interfaces on 4 cores (8 threads): `test` 3.4–4.0 s (was 25–27), `validate` 4.3–7 s (was 28).
- **When it's different:** a test that waits on the clock (a busy loop, a timer) takes longer while the machine is busy with the others, so one close to a test's time limit (5 s, or `ductus test --timeout`; the same for every interface, whatever its `timeout`) can be stopped where it passed alone. Nothing else is shared between interfaces' tests: one interface's code can't see what another's set.
- **What to do:** keep each test well under its limit (or raise it with `--timeout` for a CI machine you know is busy); on a CI machine that runs other jobs at once, expect the time to grow with the load, not the results to change.

## A quoted number in an environment file is text (level 1)
- **What:** a setting that's only a reference keeps the variable's type, so `port: ${LAB_PORT}` with `LAB_PORT: "6670"` in `environments/dev.yaml` is the text "6670", and the interface is refused: "invalid type: string "6670", expected u16". `LAB_PORT: 6670` is the number.
- **What to do:** write numbers in environment files without quotes. Quote only what YAML would otherwise read wrongly (a value starting with `*`, `&`, `{` or `[`; `yes`/`no` meant as text; a time like `07:00`).

## VS Code's Test Explorer shows the tests as they were last listed (level 1)
- **What:** the [Ductus extension](../write/vscode.md) lists the tests with `ductus test --list` when the workspace opens and again when you **save** a test file or an interface.yaml. A test you've typed but not saved isn't in the tree yet; one renamed shows its new name after the save. A run still runs what's in the files: a test the tree doesn't know yet is added when its result arrives.
- **Why:** listing loads every test file of the project in the engine's runtime (a few hundred milliseconds): once per save, not per keystroke.
- **What to do:** save, or click **Refresh Tests** in the Test Explorer.

## VS Code's "used by" lines and go-to-definition are as of the last save (level 1)
- **What:** with the [Ductus extension](../write/vscode.md#the-code-and-interfaceyaml-together), the `used by adt-in → lab` line above a function, F12 from interface.yaml to the function and the peek back come from the last `ductus validate` run (when the workspace opens, and after each save). Rename a function or change `transform:` and they follow after you save; a file with unsaved changes shows no `used by` lines and F12 from it does nothing. With `ductus.validateOnSave: false` they're as of the last **Ductus: Validate the project**.
- **Why:** which functions interface.yaml names, and where each is declared (through re-exports into shared files), is what validate already works out with the engine's own rules; one run per save, not per keystroke. A file being edited has lines that may have moved since, so it shows nothing rather than a line in the wrong place.
- **What to do:** save. A function with no `used by` line after the save is one no interface runs (or its name is mistyped: Problems has `DUC125` then).

## Problems shows Ductus's findings; TypeScript's come from VS Code itself (level 1)
- **What:** with the [Ductus extension](../write/vscode.md), `ductus validate`'s findings appear in VS Code's Problems view when the workspace opens and after each save (about a second later on a small project; once for several saves close together), except TypeScript's own errors (`TS…`): VS Code's TypeScript already shows those as you type, so they'd be there twice. `ductus validate` in a terminal or CI shows them all. Notes about what wasn't checked (`DUC390`, no database given) aren't shown.
- **Why:** each finding once, from whoever finds it first; validate's type check needs the file saved, VS Code's doesn't.
- **And the versions differ:** `validate` checks with the TypeScript 7 that ships with Ductus (its last line says which: `types: no errors (TypeScript 7.0.2)`); VS Code checks with the TypeScript it carries, usually an older one. With the options `ductus types` writes in tsconfig.json they agree on almost everything, but a rare error only one of them shows is possible; the deploy gate goes by validate's.
- **What to do:** nothing; turn the on-save check off with the setting `ductus.validateOnSave: false` and run **Ductus: Validate the project** when you like. To have VS Code check as validate does, install Microsoft's "TypeScript (Native Preview)" extension, TypeScript 7 in the editor.
