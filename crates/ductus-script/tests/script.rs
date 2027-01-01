use ductus_script::{Cause, DEFAULT_FORMATS, Function, Isolate, Runaway};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Write files into a fresh temp directory and return it.
fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, content) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    dir
}

const ADT: &str = "MSH|^~\\&|EPIC|HOSP|DUCTUS|HOSP|20261005120000||ADT^A08|1|P|2.5\rPID|1||123456^^^MRN||smith^john\r";

#[test]
fn sdk_test_suite_passes() {
    let rt = rt();
    let _guard = rt.enter();
    let suite: Vec<PathBuf> = ["hl7", "formats", "services", "paths", "schema"]
        .iter()
        .map(|s| workspace().join(format!("sdk/tests/{s}.test.ts")))
        .collect();
    let paths: Vec<&Path> = suite.iter().map(PathBuf::as_path).collect();
    // The key paths both the engine's reader and the SDK are tested against (`paths.test.ts`).
    let key_paths = std::fs::read_to_string(workspace().join("sdk/tests/key-paths.json")).unwrap();
    let fixtures = serde_json::json!({ "adt.hl7": ADT, "key-paths.json": key_paths }).to_string();
    let mut isolate = rt.block_on(Isolate::tests(&paths, &fixtures, ductus_script::DEFAULT_FORMATS)).unwrap();
    let report: serde_json::Value = serde_json::from_str(&rt.block_on(isolate.run_tests()).unwrap()).unwrap();
    let results = report.as_array().unwrap();
    assert!(results.len() >= 53, "expected the full suite, got {}", results.len());
    let failures: Vec<_> = results.iter().filter(|r| r["ok"] != true).collect();
    assert!(failures.is_empty(), "SDK test failures:\n{failures:#?}");
}

/// Interface code reaches the engine's services and nothing else native: walks everything that can
/// be reached from `globalThis` (properties, accessors, prototypes) for one of deno_core's own
/// operations (F34: `Deno.core.ops.op_panic()` aborted the engine).
#[test]
fn interface_code_reaches_no_native_operation_but_the_services() {
    let dir = project(&[(
        "a.test.ts",
        r#"import { test, expect } from "@ductus/sdk";
test("walk", () => {
  const g = globalThis as any;
  const seen = new Set<unknown>([g]);
  const todo: [string, any][] = [["globalThis", g]];
  const found: string[] = [];
  while (todo.length > 0) {
    const [path, at] = todo.pop()!;
    const next = (name: string, value: unknown) => {
      if ((typeof value !== "object" && typeof value !== "function") || value === null || seen.has(value)) return;
      seen.add(value);
      todo.push([`${path}.${name}`, value]);
    };
    next("__proto__", Object.getPrototypeOf(at));
    for (const key of Reflect.ownKeys(at)) {
      if (/^op_|^(core|ops|Deno|__bootstrap|primordials)$/.test(String(key))) found.push(`${path}.${String(key)}`);
      const property = Object.getOwnPropertyDescriptor(at, key);
      for (const value of [property?.value, property?.get, property?.set]) next(String(key), value);
    }
  }
  expect(found).toEqual([]);
  expect(seen.size > 500).toBe(true);
  expect(typeof g.__ductus_ops.fetch).toBe("function");
});"#,
    )]);
    let rt = rt();
    let _guard = rt.enter();
    let file = dir.path().join("a.test.ts");
    let mut isolate = rt.block_on(Isolate::tests(&[file.as_path()], "{}", ductus_script::DEFAULT_FORMATS)).unwrap();
    let report: serde_json::Value = serde_json::from_str(&rt.block_on(isolate.run_tests()).unwrap()).unwrap();
    assert_eq!(report[0]["ok"], true, "{report}");
}

#[test]
fn minimal_test_suite_runs() {
    let dir = project(&[(
        "a.test.ts",
        "import { test, expect, fixture } from \"@ductus/sdk\";\ntest(\"one\", () => expect(fixture(\"f\")).toBe(\"x\"));\ntest(\"two\", () => expect(1).toBe(2));",
    )]);
    let rt = rt();
    let _guard = rt.enter();
    let file = dir.path().join("a.test.ts");
    let mut isolate =
        rt.block_on(Isolate::tests(&[file.as_path()], r#"{"f":"x"}"#, ductus_script::DEFAULT_FORMATS)).unwrap();
    let report: serde_json::Value = serde_json::from_str(&rt.block_on(isolate.run_tests()).unwrap()).unwrap();
    assert_eq!(report[0]["ok"], true, "{report}");
    assert_eq!(report[1]["ok"], false, "{report}");
    assert!(report[1]["error"].as_str().unwrap().contains("expected 2, got 1"), "{report}");
}

#[test]
fn transform_edits_filters_and_imports_siblings() {
    let dir = project(&[
        (
            "transform.ts",
            r#"import type { Message } from "@ductus/sdk";
import { tag } from "./lib/tag.ts";
export function transform(msg: Message) {
  if (msg.MSH[9][2] === "A01") return null;
  msg.PID[5][1] = msg.PID[5][1].toUpperCase();
  msg.add("ZDU", [tag()]);
  return msg;
}"#,
        ),
        ("lib/tag.ts", "export const tag = (): string => \"relayed\";"),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut isolate = rt.block_on(Isolate::interface(&dir.path().join("transform.ts"))).unwrap();

    let out = rt.block_on(isolate.transform(ADT)).unwrap().unwrap();
    assert!(out.contains("PID|1||123456^^^MRN||SMITH^john\r"), "{out}");
    assert!(out.ends_with("ZDU|relayed\r"), "{out}");

    let a01 = ADT.replace("ADT^A08", "ADT^A01");
    assert_eq!(rt.block_on(isolate.transform(&a01)).unwrap(), None);
}

/// What an interface's code version counts (0.7.3): its module and every project file it imports,
/// through shared files, including `import("...")` that hasn't run yet and type-only imports; not
/// the SDK, not files nothing imports; texts normalized, so CRLF reads as LF.
#[test]
fn code_files_are_everything_an_interface_imports() {
    let dir = project(&[
        (
            "interfaces/a/transform.ts",
            "import type { Message } from \"@ductus/sdk\";\r\nimport type { Shape } from \"./shape.ts\";\r\nimport { tag } from \"../../lib/tag.ts\";\r\nexport async function transform(msg: Message) {\r\n  if (msg.MSH[9][2] === \"A01\") { const m = await import(\"./later.ts\"); m.later(); }\r\n  const s: Shape = { tag: tag() };\r\n  msg.add(\"ZDU\", [s.tag]);\r\n  return msg;\r\n}\r\n",
        ),
        ("interfaces/a/shape.ts", "export interface Shape { tag: string }\n"),
        ("interfaces/a/later.ts", "export const later = () => 1;\n"),
        ("lib/tag.ts", "export { tag } from \"./words.ts\";\n"),
        ("lib/words.ts", "\u{feff}export const tag = (): string => \"relayed\";\n"),
        ("lib/unrelated.ts", "export const nobody = 1;\n"),
        ("interfaces/b/transform.ts", "export function transform(m: unknown) { return m; }\n"),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut isolate = Isolate::host();
    let a = dir.path().join("interfaces/a/transform.ts");
    let b = dir.path().join("interfaces/b/transform.ts");
    rt.block_on(isolate.add_interface(&a)).unwrap();
    rt.block_on(isolate.add_interface(&b)).unwrap();
    let root = ductus_script::loaded_path(dir.path()).unwrap();
    let names = |files: &[ductus_script::CodeFile]| -> Vec<String> {
        files.iter().map(|f| f.path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/")).collect()
    };
    let files = isolate.code_files(std::slice::from_ref(&a)).unwrap();
    assert_eq!(
        names(&files),
        ["interfaces/a/later.ts", "interfaces/a/shape.ts", "interfaces/a/transform.ts", "lib/tag.ts", "lib/words.ts"]
    );
    let transform = files.iter().find(|f| f.path.ends_with("transform.ts")).unwrap();
    assert!(!transform.text.contains('\r'), "CRLF read as LF");
    let words = files.iter().find(|f| f.path.ends_with("words.ts")).unwrap();
    assert!(words.text.starts_with("export"), "no byte order mark");
    use sha2::Digest;
    assert_eq!(transform.hash, <[u8; 32]>::from(sha2::Sha256::digest(transform.text.as_bytes())));
    assert_eq!(names(&isolate.code_files(std::slice::from_ref(&b)).unwrap()), ["interfaces/b/transform.ts"]);

    // Forgotten after asking: a file read later (the dynamic import running) is recorded then.
    isolate.forget_code_files();
    let a01 = ADT.replace("ADT^A08", "ADT^A01");
    rt.block_on(isolate.transform(&a01)).unwrap();
    let after = names(&isolate.code_files(std::slice::from_ref(&a)).unwrap());
    assert_eq!(after.len(), 5, "still found from disk: {after:?}");
}

#[test]
fn one_isolate_hosts_many_interfaces() {
    let mut files = Vec::new();
    for i in 0..50 {
        files.push((
            format!("i{i}/transform.ts"),
            format!(
                "import type {{ Message }} from \"@ductus/sdk\";\nexport function transform(m: Message) {{ m.add(\"ZIF\", [\"{i}\"]); return m; }}"
            ),
        ));
    }
    let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let dir = project(&refs);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host();
    let ids: Vec<_> = (0..50)
        .map(|i| rt.block_on(host.add_interface(&dir.path().join(format!("i{i}/transform.ts")))).unwrap())
        .collect();
    for (i, id) in ids.iter().enumerate().rev() {
        let out = rt.block_on(host.transform_with(*id, ADT)).unwrap().unwrap();
        assert!(out.ends_with(&format!("ZIF|{i}\r")), "{out}");
    }
}

/// The shared-pool isolation guarantees documented in docs/shared-pool.md.
#[test]
fn shared_isolate_scoping_rules() {
    let counter = r#"import type { Message } from "@ductus/sdk";
let count = 0;                                   // module scope: private to this interface
export function transform(m: Message) { count++; m.add("ZCT", [String(count)]); return m; }"#;
    let dir = project(&[
        ("a/transform.ts", counter),
        ("b/transform.ts", counter),
        (
            "c/transform.ts",
            r#"import type { Message } from "@ductus/sdk";
import { bump } from "../lib/shared.ts";
export function transform(m: Message) { m.add("ZSH", [String(bump())]); return m; }"#,
        ),
        (
            "d/transform.ts",
            r#"import type { Message } from "@ductus/sdk";
import { bump } from "../lib/shared.ts";
export function transform(m: Message) { m.add("ZSH", [String(bump())]); return m; }"#,
        ),
        ("lib/shared.ts", "let n = 0;\nexport const bump = () => ++n;"),
        ("e/transform.ts", "export function transform(m: unknown) { undeclared = 1; return m; }"),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host();
    let mut load = |name: &str| rt.block_on(host.add_interface(&dir.path().join(name))).unwrap();
    let (a, b, c, d, e) = (
        load("a/transform.ts"),
        load("b/transform.ts"),
        load("c/transform.ts"),
        load("d/transform.ts"),
        load("e/transform.ts"),
    );

    let last = |out: String| out.trim_end().rsplit('\r').next().unwrap().to_string();
    // Same variable name in two interfaces: independent.
    assert_eq!(last(rt.block_on(host.transform_with(a, ADT)).unwrap().unwrap()), "ZCT|1");
    assert_eq!(last(rt.block_on(host.transform_with(a, ADT)).unwrap().unwrap()), "ZCT|2");
    assert_eq!(last(rt.block_on(host.transform_with(b, ADT)).unwrap().unwrap()), "ZCT|1");
    // A shared library file is ONE module instance: its state is shared.
    assert_eq!(last(rt.block_on(host.transform_with(c, ADT)).unwrap().unwrap()), "ZSH|1");
    assert_eq!(last(rt.block_on(host.transform_with(d, ADT)).unwrap().unwrap()), "ZSH|2");
    // Modules are strict: assigning an undeclared variable is an error, not a global.
    let err = rt.block_on(host.transform_with(e, ADT)).unwrap_err().to_string();
    assert!(err.contains("undeclared is not defined"), "{err}");
}

/// Several destinations: one module, one function each (sharing the module's state), each with
/// its own output format, and `meta` as the second argument.
#[test]
fn one_module_several_functions_with_meta() {
    let dir = project(&[
        (
            "adt/transform.ts",
            r#"import { kill, type Message, type Meta } from "@ductus/sdk";
let calls = 0;
export function transform(m: Message, meta: Meta) { m.add("ZID", [String(meta.id), meta.destination, String(++calls)]); return m; }
export function toBilling(m: Message, meta: Meta) {
  if (m.PID[3][1] === "999") return kill("not billable");
  return { id: meta.id, mrn: m.PID[3][1], calls: ++calls };
}"#,
        ),
        ("fax/transform.ts", "export function transform(m: unknown) { return m; }"),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host();
    let module = dir.path().join("adt/transform.ts");
    let json = r#"{"input":{"kind":"hl7"},"output":{"kind":"json"}}"#;
    let function = |name, formats| Some(Function { module: &module, name, formats });
    let (interface, f) = rt
        .block_on(host.add_functions(&[function("transform", DEFAULT_FORMATS), function("toBilling", json)], SECOND))
        .unwrap();
    let f: Vec<_> = f.into_iter().map(Option::unwrap).collect();
    assert_eq!((host.interface_of(f[0]), host.interface_of(f[1])), (interface, interface));

    let mut run = |function, raw: &str, destination: &str| {
        let meta = format!(r#"{{"id":42,"receivedAt":"2026-10-07T12:00:00Z","destination":"{destination}"}}"#);
        match host.begin_function(function, raw, Some(&meta)).unwrap() {
            ductus_script::Call::Done(out) => out,
            ductus_script::Call::Pending(_) => panic!("sync functions finish at once"),
        }
    };
    let lab = run(f[0], ADT, "lab").unwrap();
    assert!(lab.trim_end().ends_with("ZID|42|lab|1"), "{lab}");
    let billing: serde_json::Value = serde_json::from_str(&run(f[1], ADT, "billing").unwrap()).unwrap();
    assert_eq!(billing, serde_json::json!({ "id": 42, "mrn": "123456", "calls": 2 }), "module state is shared");
    let unbillable = run(f[1], &ADT.replace("123456", "999"), "billing").unwrap();
    assert!(unbillable.starts_with(ductus_script::KILL) && unbillable.ends_with("not billable"));

    // A function the config names but the module doesn't export fails the load, by name.
    let fax = dir.path().join("fax/transform.ts");
    let missing = Some(Function { module: &fax, name: "toFax", formats: DEFAULT_FORMATS });
    let err = rt.block_on(host.add_functions(&[missing], SECOND)).unwrap_err();
    assert!(format!("{err:#}").contains("must export a function named `toFax`"), "{err:#}");
}

/// `add_functions_timed` (the bench's): the function's output, and four stamps a call in
/// order (start, message read, result there, serialized), for an async function too, its result
/// stamped once its promise settles (after what it did past its `await`). Without `time_stages`
/// nothing is kept.
#[test]
fn timed_functions_stamp_each_stage_and_answer_as_untimed_ones() {
    let dir = project(&[(
        "t.ts",
        r#"import type { Message } from "@ductus/sdk";
export function plain(m: Message) { m.set("MSH-5", "LAB"); return m; }
export async function later(m: Message) {
  await Promise.resolve();
  const until = Date.now() + 20;
  while (Date.now() < until) {}
  return { mrn: m.PID[3][1] };
}"#,
    )]);
    let rt = rt();
    let _guard = rt.enter();
    let module = dir.path().join("t.ts");
    let json = r#"{"input":{"kind":"hl7"},"output":{"kind":"json"}}"#;
    let function = |name, formats| Some(Function { module: &module, name, formats });
    let functions = [function("plain", DEFAULT_FORMATS), function("later", json)];
    let mut timed = Isolate::host();
    let (_, f) = rt.block_on(timed.add_functions_timed(&functions, SECOND)).unwrap();
    let (plain, later) = (f[0].unwrap(), f[1].unwrap());
    let local = tokio::task::LocalSet::new();

    assert!(local.block_on(&rt, timed.call_function(plain, ADT, None)).is_ok());
    assert!(timed.take_stamps().is_empty(), "kept only after time_stages");
    timed.time_stages();
    // (One isolate a thread: the SDK's own test compares the twin's answers with `__invoke`'s.)
    let out = local.block_on(&rt, timed.call_function(plain, ADT, None)).unwrap().unwrap();
    assert!(out.starts_with("MSH|^~\\&|EPIC|HOSP|LAB|"), "{out}");
    let stamps = timed.take_stamps();
    assert_eq!(stamps.iter().map(|s| s.0).collect::<Vec<_>>(), [0, 1, 2, 3]);
    assert!(stamps.windows(2).all(|w| w[0].1 <= w[1].1));

    let out = local.block_on(&rt, timed.call_function(later, ADT, None)).unwrap();
    assert_eq!(out.as_deref(), Some(r#"{"mrn":"123456"}"#));
    let stamps = timed.take_stamps();
    assert_eq!(stamps.iter().map(|s| s.0).collect::<Vec<_>>(), [0, 1, 2, 3]);
    assert!(
        // 20 ms by `Date.now()`, which counts whole milliseconds: at least 19 by the clock.
        stamps[2].1 - stamps[1].1 >= Duration::from_millis(19),
        "the function's stage holds what it did after its await: {:?}",
        stamps[2].1 - stamps[1].1
    );

    // A function that throws is stamped up to its throw, sync or async, and its error is as before.
    let dir2 = project(&[(
        "q.ts",
        r#"import { quarantine } from "@ductus/sdk";
export function now() { throw quarantine("no provider"); }
export async function later() { await Promise.resolve(); throw quarantine("no provider"); }"#,
    )]);
    let module = dir2.path().join("q.ts");
    let throwing = [
        Some(Function { module: &module, name: "now", formats: DEFAULT_FORMATS }),
        Some(Function { module: &module, name: "later", formats: DEFAULT_FORMATS }),
    ];
    let f = rt.block_on(timed.add_functions_timed(&throwing, SECOND)).unwrap().1;
    for function in f.into_iter().flatten() {
        let err = local.block_on(&rt, timed.call_function(function, ADT, None)).unwrap_err();
        assert!(format!("{err:#}").contains("no provider"), "{err:#}");
        assert_eq!(timed.take_stamps().iter().map(|s| s.0).collect::<Vec<_>>(), [0, 1, 2]);
    }
}

/// Each destination in a file of its own (0.7.4.1): one interface, a function per file, a
/// destination without code (None), and state: each file's own, a file both import shared.
#[test]
fn each_destination_in_a_file_of_its_own() {
    let dir = project(&[
        ("adt/shared.ts", "let seen = 0;\nexport function count(): number { return ++seen; }"),
        (
            "adt/lab.ts",
            r#"import type { Message } from "@ductus/sdk";
import { count } from "./shared.ts";
let mine = 0;
export function transform(m: Message) { m.add("ZLB", [String(++mine), String(count())]); return m; }"#,
        ),
        (
            "adt/billing.ts",
            r#"import type { Message } from "@ductus/sdk";
import { count } from "./shared.ts";
let mine = 0;
export function toBilling(m: Message) { return { mine: ++mine, shared: count() }; }"#,
        ),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host();
    let (lab, billing) = (dir.path().join("adt/lab.ts"), dir.path().join("adt/billing.ts"));
    let json = r#"{"input":{"kind":"hl7"},"output":{"kind":"json"}}"#;
    let functions = [
        None, // `archive`: no code, messages as they came
        Some(Function { module: &billing, name: "toBilling", formats: json }),
        Some(Function { module: &lab, name: "transform", formats: DEFAULT_FORMATS }),
    ];
    let (interface, f) = rt.block_on(host.add_functions(&functions, SECOND)).unwrap();
    assert!(f[0].is_none());
    let (billing_f, lab_f) = (f[1].unwrap(), f[2].unwrap());
    assert_eq!((host.interface_of(billing_f), host.interface_of(lab_f)), (interface, interface));
    let mut run = |function| match host.begin_function(function, ADT, None).unwrap() {
        ductus_script::Call::Done(out) => out.unwrap(),
        ductus_script::Call::Pending(_) => panic!("sync functions finish at once"),
    };
    let first = run(lab_f);
    assert!(first.trim_end().ends_with("ZLB|1|1"), "{first}");
    let billed: serde_json::Value = serde_json::from_str(&run(billing_f)).unwrap();
    assert_eq!(billed, serde_json::json!({ "mine": 1, "shared": 2 }), "its own state; the imported file's shared");
    // Every file both destinations run, the shared one once.
    let files: Vec<String> = host
        .code_files(&[lab.clone(), billing.clone()])
        .unwrap()
        .iter()
        .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(files, ["billing.ts", "lab.ts", "shared.ts"]);
}

/// A project folder whose files changed on disk (a reload in folder mode, 0.7.5.3): loaded again
/// under a new generation, the interface's file and the shared file it imports are new modules,
/// read again (the new text, fresh module state); loaded again under the old generation (code put
/// back after a failed reload), they are the old modules, whatever the disk holds now. The files a
/// version counts name the plain paths (errors too: `errors` tests).
#[test]
fn a_new_generation_loads_changed_files_again_and_an_old_one_gets_its_modules_back() {
    let dir = project(&[
        ("lib/shared.ts", "let n = 0;\nexport const count = () => ++n;\nexport const label = \"one\";\n"),
        (
            "adt/t.ts",
            "import type { Message } from \"@ductus/sdk\";\nimport { count, label } from \"../lib/shared.ts\";\n\
             export function transform(m: Message) { m.add(\"ZGN\", [label, String(count())]); return m; }\n",
        ),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host();
    let module = dir.path().join("adt/t.ts");
    let transform = || Some(Function { module: &module, name: "transform", formats: DEFAULT_FORMATS });
    let zgn = |out: String| out.split('\r').find(|s| s.starts_with("ZGN")).unwrap().to_string();
    let load = |host: &mut Isolate, generation| {
        host.set_generation(generation);
        rt.block_on(host.add_functions(&[transform()], SECOND)).unwrap().1[0].unwrap()
    };
    let start = load(&mut host, 0);
    let call = |host: &mut Isolate, f| match host.begin_function(f, ADT, None).unwrap() {
        ductus_script::Call::Done(out) => zgn(out.unwrap()),
        ductus_script::Call::Pending(_) => panic!("sync"),
    };
    assert_eq!(call(&mut host, start), "ZGN|one|1");
    assert_eq!(call(&mut host, start), "ZGN|one|2");

    std::fs::write(
        dir.path().join("lib/shared.ts"),
        "let n = 100;\nexport const count = () => ++n;\nexport const label = \"two\";\n",
    )
    .unwrap();
    let reloaded = load(&mut host, 1);
    assert_eq!(call(&mut host, reloaded), "ZGN|two|101", "the shared file read again: its new text, fresh state");
    let files = host.code_files(std::slice::from_ref(&module)).unwrap();
    let names: Vec<String> = files.iter().map(|f| f.path.to_string_lossy().replace('\\', "/")).collect();
    assert!(names.iter().all(|n| !n.contains('?')), "plain paths: {names:?}");
    assert!(files.iter().any(|f| f.text.contains("\"two\"")), "the version counts the new text");

    let put_back = load(&mut host, 0);
    assert_eq!(call(&mut host, put_back), "ZGN|one|3", "the old modules, their state kept, not the disk's text");
    assert_eq!(call(&mut host, start), "ZGN|one|4", "the same module the start loaded");
}

const SECOND: Duration = Duration::from_secs(1);

/// Measures what code loaded again costs an isolate (0.7.5.3.3's count of superseded code): an
/// interface loaded `LOADS` times under new generations, each called a few times (so its functions
/// compile, as a running interface's do), for a small and a large file. Prints the heap after a
/// full collection and the process's resident memory, per load and per byte of source.
/// `cargo test -p ductus-script --release --test script -- --ignored --nocapture superseded_code_costs`
#[test]
#[ignore = "a measurement: run by hand"]
fn superseded_code_costs() {
    const LOADS: u64 = 300;
    let resident = || {
        let statm = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
        statm.split_whitespace().nth(1).and_then(|p| p.parse::<usize>().ok()).unwrap_or(0) * 4096
    };
    // A plausible interface: `functions` small functions doing HL7 edits, and a shared file.
    let source = |functions: usize| {
        let mut s =
            String::from("import type { Message } from \"@ductus/sdk\";\nimport { tag } from \"../lib/shared.ts\";\n");
        for i in 0..functions {
            s.push_str(&format!(
                "function step{i}(m: Message) {{\n  const id = m.get(\"PID-3.1\");\n  if (id.length > {i}) {{ m.set(\"PID-19\", id.slice(0, 4) + \"-{i}\"); }}\n  m.set(\"ZST-{n}\", tag(\"{i}\"));\n}}\n",
                n = i % 9 + 1
            ));
        }
        s.push_str("export function transform(m: Message) {\n  m.add(\"ZST\");\n");
        for i in 0..functions {
            s.push_str(&format!("  step{i}(m);\n"));
        }
        s.push_str("  return m;\n}\n");
        s
    };
    let rt = rt();
    let _guard = rt.enter();
    for functions in [4, 150] {
        let text = source(functions);
        let shared = "export const tag = (s: string) => `t-${s}`;\n";
        let dir = project(&[("lib/shared.ts", shared), ("adt/t.ts", &text)]);
        let bytes = text.len() + shared.len();
        let module = dir.path().join("adt/t.ts");
        let mut host = Isolate::host();
        let load = |host: &mut Isolate, generation| {
            host.set_generation(generation);
            let f = rt
                .block_on(host.add_functions(
                    &[Some(Function { module: &module, name: "transform", formats: DEFAULT_FORMATS })],
                    SECOND,
                ))
                .unwrap()
                .1[0]
                .unwrap();
            for _ in 0..3 {
                match host.begin_function(f, ADT, None).unwrap() {
                    ductus_script::Call::Done(out) => drop(out.unwrap()),
                    ductus_script::Call::Pending(_) => panic!("sync"),
                }
            }
            host.forget_code_files();
        };
        load(&mut host, 0);
        let (heap0, rss0) = (host.heap_used_collected(), resident());
        for generation in 1..=LOADS {
            load(&mut host, generation);
        }
        let (heap1, rss1) = (host.heap_used_collected(), resident());
        let per_load = |a: usize, b: usize| (b.saturating_sub(a)) as f64 / LOADS as f64;
        println!(
            "{functions} functions, {bytes} bytes of source: heap {:.1} KB/load ({:.1}x source), resident {:.1} KB/load ({:.1}x source); heap {} -> {} KB",
            per_load(heap0, heap1) / 1024.0,
            per_load(heap0, heap1) / bytes as f64,
            per_load(rss0, rss1) / 1024.0,
            per_load(rss0, rss1) / bytes as f64,
            heap0 / 1024,
            heap1 / 1024,
        );
    }
}

/// A replay's isolate (`pin_clock`): `new Date()` and `Date.now()` give the time it's set to, also
/// across an await and in top-level code; `Math.random` repeats for the same seed; `new Date(x)`,
/// `Date.UTC` and `instanceof Date` work as before.
#[test]
fn a_pinned_clock_and_seeded_random_repeat_exactly() {
    let dir = project(&[(
        "adt/transform.ts",
        r#"import { db, type Message } from "@ductus/sdk";
const loaded = Date.now();
export async function transform(m: Message) {
  const before = new Date().toISOString();
  await db("RESOURCE").query("SELECT 1", [1]);
  const pinned = new Date();
  m.add("ZCL", [String(loaded), before, pinned.toISOString(), String(Date.now()), String(pinned instanceof Date),
    new Date(Date.UTC(2020, 0, 2)).toISOString(), String(Math.random()), String(Math.random()), typeof Date()]);
  return m;
}"#,
    )]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host_with(Some(std::rc::Rc::new(FakeServices)));
    host.pin_clock().unwrap();
    host.set_clock(1_000.0, 0).unwrap();
    let module = dir.path().join("adt/transform.ts");
    let transform = Some(Function { module: &module, name: "transform", formats: DEFAULT_FORMATS });
    let (_, f) = rt.block_on(host.add_functions(&[transform], SECOND)).unwrap();
    let f0 = f[0].unwrap();
    let mut run = |ms: f64, seed: u32| {
        host.set_clock(ms, seed).unwrap();
        let out = rt.block_on(host.call_function(f0, ADT, None)).unwrap().unwrap();
        out.lines().flat_map(|l| l.split('\r')).find(|s| s.starts_with("ZCL")).unwrap().to_string()
    };
    let at = 1_793_016_000_000.0; // 2026-10-26T12:00:00Z
    let first = run(at, 7);
    let fields: Vec<&str> = first.split('|').collect();
    assert_eq!(
        &fields[1..6],
        ["1000", "2026-10-26T12:00:00.000Z", "2026-10-26T12:00:00.000Z", "1793016000000", "true"]
    );
    assert_eq!(fields[6], "2020-01-02T00:00:00.000Z");
    assert_ne!(fields[7], fields[8], "a sequence, not one value");
    assert_eq!(fields[9], "string");
    assert_eq!(run(at, 7), first, "the same clock and seed: the same output");
    let other = run(at + 1.0, 8);
    assert_ne!(other, first);
    assert_eq!(run(at, 7), first, "and back again");
}

/// Stand-in for the engine's services: a slow "database", one variable.
struct FakeServices;

impl ductus_script::Services for FakeServices {
    fn db_query(
        &self,
        resource: &str,
        _sql: &str,
        params: Vec<serde_json::Value>,
    ) -> ductus_script::BoxFuture<Vec<serde_json::Value>> {
        let resource = resource.to_string();
        Box::pin(async move {
            // `stuck`: a call that outlasts any test (one in flight while code loads).
            let wait = if resource == "stuck" { 300_000 } else { 50 };
            tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
            if resource == "down" {
                anyhow::bail!("{} connection refused", ductus_script::TRANSIENT);
            }
            Ok(vec![serde_json::json!({ "name": "SMITH", "mrn": params[0] })])
        })
    }
    fn db_execute(&self, _: &str, _: &str, _: Vec<serde_json::Value>) -> ductus_script::BoxFuture<u64> {
        Box::pin(async { Ok(1) })
    }
    /// Answers with the status given in the path (`/status/503`) and echoes the request.
    fn fetch(&self, r: ductus_script::FetchRequest) -> ductus_script::BoxFuture<ductus_script::FetchResponse> {
        Box::pin(async move {
            if r.url.contains("unreachable") {
                anyhow::bail!("{} {} {} failed: connection refused", ductus_script::TRANSIENT, r.method, r.url);
            }
            let status = r.url.rsplit_once("/status/").and_then(|(_, s)| s.get(..3)?.parse().ok()).unwrap_or(200);
            let echo = serde_json::json!({
                "api": r.api, "method": r.method, "url": r.url, "headers": r.headers, "body": r.body, "timeout": r.timeout_ms,
            });
            Ok(ductus_script::FetchResponse { status, headers: Default::default(), body: echo.to_string() })
        })
    }
    fn variable(&self, name: &str) -> Option<String> {
        (name == "FACILITY").then(|| "FACILITY-A".to_string())
    }
    fn secret(&self, _: &str) -> anyhow::Result<Option<String>> {
        Ok(None)
    }
}

const LOOKUP: &str = r#"import { db, env, type Message } from "@ductus/sdk";
export async function transform(msg: Message) {
  const row = await db("RESOURCE").one<{ name: string }>("SELECT name FROM patients WHERE mrn = $1", [msg.PID[3][1]]);
  msg.add("ZLK", [row?.name ?? "", env("FACILITY")]);
  return msg;
}"#;

#[test]
fn async_transforms_use_databases_and_variables() {
    let dir = project(&[
        ("ok/transform.ts", &LOOKUP.replace("RESOURCE", "patients")),
        ("down/transform.ts", &LOOKUP.replace("RESOURCE", "down")),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host_with(Some(std::rc::Rc::new(FakeServices)));
    let ok = rt.block_on(host.add_interface(&dir.path().join("ok/transform.ts"))).unwrap();
    let down = rt.block_on(host.add_interface(&dir.path().join("down/transform.ts"))).unwrap();

    let out = rt.block_on(host.transform_with(ok, ADT)).unwrap().unwrap();
    assert!(out.ends_with("ZLK|SMITH|FACILITY-A\r"), "{out}");

    let err = rt.block_on(host.transform_with(down, ADT)).unwrap_err().to_string();
    assert!(err.contains(ductus_script::TRANSIENT) && err.contains("connection refused"), "{err}");
}

/// Loading code into a running isolate (a deploy in place) doesn't wait for another interface's
/// call in flight: before 0.7.5.1's close the load drove the event loop until idle, so every
/// interface on the thread waited for the slowest call (and it counted against the load's timeout).
#[test]
fn code_loads_while_another_interface_s_call_is_in_flight() {
    let dir = project(&[
        ("stuck/transform.ts", &LOOKUP.replace("RESOURCE", "stuck")),
        ("next/transform.ts", &LOOKUP.replace("RESOURCE", "patients")),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host_with(Some(std::rc::Rc::new(FakeServices)));
    let stuck = rt.block_on(host.add_interface(&dir.path().join("stuck/transform.ts"))).unwrap();
    let in_flight = match host.begin(stuck, ADT).unwrap() {
        ductus_script::Call::Pending(p) => p,
        ductus_script::Call::Done(_) => panic!("the transform awaits its lookup"),
    };
    let loaded = rt.block_on(async {
        tokio::time::timeout(
            std::time::Duration::from_secs(20),
            host.add_interface(&dir.path().join("next/transform.ts")),
        )
        .await
    });
    let next = loaded.expect("the load waited for the other interface's call").unwrap();
    // The new code runs, the call still in flight.
    let out = rt.block_on(host.transform_with(next, ADT)).unwrap().unwrap();
    assert!(out.ends_with("ZLK|SMITH|FACILITY-A\r"), "{out}");
    drop(in_flight);
}

/// A module that throws at its top level doesn't load, and says why: deno_core resolves its
/// evaluation with Ok and reports the exception through the event loop (a load that only
/// watched the evaluation took it as loaded: "entry not installed", 0.7.5.1).
#[test]
fn a_module_that_throws_at_its_top_level_doesn_t_load() {
    let dir = project(&[
        (
            "bad/transform.ts",
            "throw new Error(\"read the table in a transform\");\nexport function transform(m: unknown) { return m; }\n",
        ),
        ("good/transform.ts", "export function transform(m: unknown) { return m; }\n"),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host();
    let err = rt.block_on(host.add_interface(&dir.path().join("bad/transform.ts"))).unwrap_err();
    assert!(format!("{err:#}").contains("read the table in a transform"), "{err:#}");
    // The isolate goes on: the next interface loads and runs.
    let good = rt.block_on(host.add_interface(&dir.path().join("good/transform.ts"))).unwrap();
    assert!(rt.block_on(host.transform_with(good, ADT)).unwrap().is_some());
}

/// Hundreds of interfaces load into one isolate, each importing a shared file (a pool thread at a
/// thousand interfaces): the 0.7.5.1 load that stopped driving the event loop once idle failed
/// from about the 129th, its module's result coming a tick after the loop said it was idle.
#[test]
fn hundreds_of_interfaces_load_into_one_isolate() {
    let shared = "export const code = (c: string): string => c.toUpperCase();\n";
    let transform = "import type { Message } from \"@ductus/sdk\";\nimport { code } from \"../../lib/codes.ts\";\nexport function transform(msg: Message) {\n  msg.PID[5][1] = code(msg.PID[5][1]) + \"N\";\n  return msg;\n}\n";
    let files: Vec<(String, String)> = std::iter::once(("lib/codes.ts".to_string(), shared.to_string()))
        .chain(
            (0..300)
                .map(|i| (format!("interfaces/i{i}/transform.ts"), transform.replace("\"N\"", &format!("\"{i}\"")))),
        )
        .collect();
    let dir = project(&files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect::<Vec<_>>());
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host();
    let mut last = None;
    for i in 0..300 {
        let path = dir.path().join(format!("interfaces/i{i}/transform.ts"));
        last = Some(rt.block_on(host.add_interface(&path)).unwrap_or_else(|e| panic!("interface {i}: {e:#}")));
    }
    let out = rt.block_on(host.transform_with(last.unwrap(), ADT)).unwrap().unwrap();
    assert!(out.contains("299"), "{out}");
}

#[test]
fn fetch_goes_through_the_engine_and_retries_server_errors() {
    let transform = r#"import { fetch, type Message } from "@ductus/sdk";
export async function transform(msg: Message) {
  const r = await fetch("https://api.test/PATH", { body: { mrn: msg.PID[3][1] }, headers: { "X-Key": "k" }, query: { a: "1 2" }, RETRY });
  const echo = r.json();
  msg.add("ZFT", [String(r.status), echo.method, echo.url, echo.headers["content-type"], echo.headers["x-key"], echo.body]);
  return msg;
}"#;
    let make = |path: &str, retry: &str| transform.replace("PATH", path).replace("RETRY", retry);
    let dir = project(&[
        ("ok/transform.ts", &make("patients", "retry: true")),
        ("busy/transform.ts", &make("status/503", "retry: true")),
        ("own/transform.ts", &make("status/503", "retry: false")),
        ("down/transform.ts", &make("unreachable", "retry: true")),
        ("down-own/transform.ts", &make("unreachable", "retry: false")),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host_with(Some(std::rc::Rc::new(FakeServices)));
    let mut run = |name: &str| {
        let id = rt.block_on(host.add_interface(&dir.path().join(format!("{name}/transform.ts")))).unwrap();
        rt.block_on(host.transform_with(id, ADT)).map(Option::unwrap).map_err(|e| e.to_string())
    };

    let out = run("ok").unwrap();
    assert!(
        out.ends_with("ZFT|200|POST|https://api.test/patients?a=1%202|application/json|k|{\"mrn\":\"123456\"}\r"),
        "{out}"
    );
    let err = run("busy").unwrap_err();
    assert!(
        err.contains(&format!("{} POST https://api.test/status/503 returned 503", ductus_script::TRANSIENT)),
        "{err}"
    );
    // (The fake echoes the URL in its body, which the message previews; the label itself has no query.)
    assert!(!err.split(" returned").next().unwrap().contains("a=1"), "the query string stays out of the label: {err}");
    assert!(run("own").unwrap().contains("ZFT|503|POST"));
    let err = run("down").unwrap_err();
    assert!(err.contains(ductus_script::TRANSIENT) && err.contains("connection refused"), "{err}");
    let err = run("down-own").unwrap_err();
    assert!(!err.contains(ductus_script::TRANSIENT) && err.contains("connection refused"), "{err}");
}

#[test]
fn api_calls_reach_the_engine_with_their_name_and_path() {
    let dir = project(&[(
        "a/transform.ts",
        r#"import { api, type Message } from "@ductus/sdk";
export async function transform(msg: Message) {
  const e = (await api("empi").get(`/patients/${msg.PID[3][1]}`)).json();
  const t = (await api("empi").post("/x", "raw", { timeout: 50 })).json();
  msg.add("ZAP", [e.api, e.method, e.url, String(e.timeout), String(t.timeout), t.body]);
  return msg;
}"#,
    )]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host_with(Some(std::rc::Rc::new(FakeServices)));
    let id = rt.block_on(host.add_interface(&dir.path().join("a/transform.ts"))).unwrap();
    let out = rt.block_on(host.transform_with(id, ADT)).unwrap().unwrap();
    // No timeout given: null, so the engine uses the API's own.
    assert!(out.ends_with("ZAP|empi|GET|/patients/123456|null|50|raw\r"), "{out}");
}

#[test]
fn kill_and_quarantine_reach_the_engine() {
    let dir = project(&[
        (
            "k/transform.ts",
            r#"import { kill, type Message } from "@ductus/sdk";
export function transform(msg: Message) { return msg.PID[5][1] === "smith" ? kill("test patient") : msg; }"#,
        ),
        (
            "q/transform.ts",
            r#"import { quarantine, type Message } from "@ductus/sdk";
export function transform(msg: Message) { if (!msg.PV1.exists) throw quarantine("no visit"); return msg; }"#,
        ),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host();
    let k = rt.block_on(host.add_interface(&dir.path().join("k/transform.ts"))).unwrap();
    let q = rt.block_on(host.add_interface(&dir.path().join("q/transform.ts"))).unwrap();

    let killed = rt.block_on(host.transform_with(k, ADT)).unwrap().unwrap();
    assert_eq!(killed.strip_prefix(ductus_script::KILL), Some("test patient"));
    let err = rt.block_on(host.transform_with(q, ADT)).unwrap_err().to_string();
    assert!(err.contains(&format!("{} no visit", ductus_script::QUARANTINE)), "{err}");
}

#[test]
fn concurrent_async_transforms_share_one_isolate() {
    use ductus_script::Call;
    let dir = project(&[("a/transform.ts", &LOOKUP.replace("RESOURCE", "patients"))]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host_with(Some(std::rc::Rc::new(FakeServices)));
    let a = rt.block_on(host.add_interface(&dir.path().join("a/transform.ts"))).unwrap();

    // Start 20 transforms before any finishes; each "query" takes 50 ms.
    let mut pending = Vec::new();
    for _ in 0..20 {
        match host.begin(a, ADT).unwrap() {
            Call::Pending(p) => pending.push(Box::pin(p)),
            Call::Done(_) => panic!("expected an async transform"),
        }
    }
    let start = std::time::Instant::now();
    let results = rt.block_on(async {
        let mut results = Vec::new();
        for mut p in pending {
            // Drive the event loop until this call settles (others progress meanwhile).
            let value = loop {
                tokio::select! {
                    v = &mut p => break v,
                    _ = std::future::poll_fn(|cx| host.poll_event_loop(cx)) => {
                        tokio::task::yield_now().await;
                    }
                }
            };
            results.push(host.settle(value).unwrap().unwrap());
        }
        results
    });
    assert_eq!(results.len(), 20);
    assert!(results.iter().all(|r| r.ends_with("ZLK|SMITH|FACILITY-A\r")));
    // Concurrent, not sequential: 20 x 50 ms would take a full second.
    assert!(start.elapsed() < std::time::Duration::from_millis(600), "took {:?}", start.elapsed());
}

#[test]
fn transform_errors_carry_the_js_message() {
    let dir = project(&[("transform.ts", "export function transform() { throw new Error(\"bad mapping\"); }")]);
    let rt = rt();
    let _guard = rt.enter();
    let mut isolate = rt.block_on(Isolate::interface(&dir.path().join("transform.ts"))).unwrap();
    let err = rt.block_on(isolate.transform(ADT)).unwrap_err().to_string();
    assert!(err.contains("bad mapping"), "{err}");
    // The isolate stays usable after an error.
    assert!(rt.block_on(isolate.transform(ADT)).is_err());
}

/// The test runner's report says where each test is, where a failed `expect` failed (also after
/// an `await`, and in `toReject`), both values of a failed comparison, and where a thrown error
/// came from, without the SDK's frames; `filter` and `list` choose and list without running.
#[test]
fn test_reports_say_where_tests_are_and_where_they_failed() {
    let dir = project(&[
        ("x/t.ts", "type A = string;\n\nexport function boom(): string {\n  throw new Error(\"no PID\");\n}\n"),
        (
            "x/t.test.ts",
            r#"import { test, expect } from "@ductus/sdk";
import { boom } from "./t.ts";

test("adds", () => {
  expect(1 + 1).toBe(2);
});

test("fails an expect", () => {
  expect(1).toBe(2);
});

test("throws", () => {
  boom();
});

test("fails after an await", async () => {
  await Promise.resolve();
  expect({ a: 1 }).toEqual({ a: 2 });
});

test("fails in toReject", async () => {
  await expect(Promise.resolve(1)).toReject("x");
});

test("fails a negated expect", () => {
  expect(1).not.toBe(1);
});
"#,
        ),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let test_file = dir.path().join("x/t.test.ts");
    let mut isolate = rt.block_on(Isolate::tests(&[&test_file], "{}", DEFAULT_FORMATS)).unwrap();
    let report = rt.block_on(isolate.run_tests_with(r#"{"places": true}"#)).unwrap();
    let report: Vec<serde_json::Value> = serde_json::from_str(&report).unwrap();
    let by_name =
        |name: &str| report.iter().find(|r| r["name"] == name).unwrap_or_else(|| panic!("{name}: {report:#?}"));
    let place = |w: &serde_json::Value| {
        let file = w["url"].as_str().unwrap().rsplit('/').next().unwrap().to_string();
        (file, w["line"].as_u64().unwrap(), w["column"].as_u64().unwrap())
    };
    let at = |file: &str, line, column| (file.to_string(), line, column);

    let adds = by_name("adds");
    assert_eq!((adds["ok"].as_bool(), place(&adds["at"])), (Some(true), at("t.test.ts", 4, 1)));
    assert!(adds.get("failedAt").is_none() && adds.get("expected").is_none(), "{adds}");

    let failed = by_name("fails an expect");
    assert_eq!(failed["error"], "expected 2, got 1");
    assert_eq!(place(&failed["at"]), at("t.test.ts", 8, 1));
    assert_eq!(place(&failed["failedAt"]), at("t.test.ts", 9, 13));
    assert_eq!((&failed["expected"], &failed["actual"]), (&"2".into(), &"1".into()));

    let thrown = by_name("throws");
    // The first project frame is in the code under test, on its `.ts` line.
    assert_eq!(place(&thrown["failedAt"]), at("t.ts", 4, 9));
    let error = thrown["error"].as_str().unwrap();
    assert!(error.starts_with("Error: no PID\n    at boom (file://") && !error.contains("ductus:///"), "{error}");

    let awaited = by_name("fails after an await");
    assert_eq!(place(&awaited["failedAt"]), at("t.test.ts", 18, 20));
    assert_eq!(awaited["expected"], "{\n  \"a\": 2\n}", "objects indented, for a side-by-side view");
    assert_eq!(awaited["actual"], "{\n  \"a\": 1\n}");

    let rejected = by_name("fails in toReject");
    assert_eq!(rejected["error"], "expected it to reject");
    // An async matcher fails after its own `await`: the test's frame is the `await` of it.
    assert_eq!(place(&rejected["failedAt"]), at("t.test.ts", 22, 3));

    let negated = by_name("fails a negated expect");
    assert_eq!(negated["error"], "not: expected 1, got 1");
    assert!(negated.get("expected").is_none(), "no side-by-side for `not`: {negated}");

    // Without `places`, only a failed test says where it is (writing a stack costs ~30 µs).
    let mut isolate = rt.block_on(Isolate::tests(&[&test_file], "{}", DEFAULT_FORMATS)).unwrap();
    let plain: Vec<serde_json::Value> = serde_json::from_str(&rt.block_on(isolate.run_tests()).unwrap()).unwrap();
    assert!(plain[0].get("at").is_none() && plain[1]["at"]["line"] == 8, "{plain:#?}");

    // Chosen by name, and listed without running.
    let mut isolate = rt.block_on(Isolate::tests(&[&test_file], "{}", DEFAULT_FORMATS)).unwrap();
    let only: Vec<serde_json::Value> =
        serde_json::from_str(&rt.block_on(isolate.run_tests_with(r#"{"filter": "fails a"}"#)).unwrap()).unwrap();
    let names: Vec<&str> = only.iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["fails an expect", "fails after an await", "fails a negated expect"]);
    let mut isolate = rt.block_on(Isolate::tests(&[&test_file], "{}", DEFAULT_FORMATS)).unwrap();
    let listed: Vec<serde_json::Value> =
        serde_json::from_str(&rt.block_on(isolate.run_tests_with(r#"{"list": true}"#)).unwrap()).unwrap();
    assert_eq!(listed.len(), 6);
    assert!(listed.iter().all(|r| r.get("ok").is_none() && r["at"]["line"].is_u64()), "{listed:#?}");

    // One test a call, by its place among those chosen (how `ductus test` runs them, 0.7.6.1),
    // nothing past the last; and by exact name (`--test`), with a filter too.
    let mut isolate = rt.block_on(Isolate::tests(&[&test_file], "{}", DEFAULT_FORMATS)).unwrap();
    let mut run = |options: &str| -> Vec<String> {
        let report: Vec<serde_json::Value> =
            serde_json::from_str(&rt.block_on(isolate.run_tests_with(options)).unwrap()).unwrap();
        report.iter().map(|r| format!("{} {}", r["name"].as_str().unwrap(), r["ok"])).collect()
    };
    assert_eq!(run(r#"{"filter": "fails a", "index": 1}"#), ["fails after an await false"]);
    assert_eq!(run(r#"{"index": 0}"#), ["adds true"]);
    assert!(run(r#"{"index": 6}"#).is_empty());
    assert_eq!(run(r#"{"names": ["throws", "fails a"], "list": true}"#), ["throws null"]);
    assert_eq!(run(r#"{"names": ["throws", "adds"], "filter": "add"}"#), ["adds true"]);
}

/// Under `ductus test`, `console` lines are each test's own (the code under test's too, after an
/// `await` too), what loading wrote comes first, and nothing reaches the process's stdout.
#[test]
fn console_lines_belong_to_their_test() {
    let dir = project(&[
        (
            "x/t.ts",
            "console.log(\"t.ts loaded\");\nexport function f(n: number) {\n  console.debug(\"f got\", n);\n  return n;\n}\n",
        ),
        (
            "x/t.test.ts",
            r#"import { test, expect } from "@ductus/sdk";
import { f } from "./t.ts";
console.info("test file loaded");
test("logs", () => {
  console.log("text", { a: 1 }, [1, "two"], null, undefined, 3n, new Map([["k", 1]]), new Set([2]));
  console.warn("warned");
  f(7);
});
test("quiet", () => {});
test("logs after an await, then fails", async () => {
  await Promise.resolve();
  console.error(new Error("boom"));
  console.assert(1 === 2, "one is not two");
  console.assert(true, "never shown");
  console.log({ toString: () => "MSH|^~\\&|A" }, () => 1, function named() {});
  expect(1).toBe(2);
});
"#,
        ),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let test_file = dir.path().join("x/t.test.ts");
    let mut isolate = rt.block_on(Isolate::tests(&[&test_file], "{}", DEFAULT_FORMATS)).unwrap();
    assert_eq!(isolate.take_console(), "t.ts loaded\ntest file loaded\n", "imports load first");
    let report: Vec<serde_json::Value> = serde_json::from_str(&rt.block_on(isolate.run_tests()).unwrap()).unwrap();
    assert_eq!(
        report[0]["output"], "text {\"a\":1} [1,\"two\"] null undefined 3n Map {\"k\":1} Set [2]\nwarned\nf got 7\n",
        "every level, objects as one line of JSON"
    );
    assert!(report[1].get("output").is_none(), "nothing written, no field: {}", report[1]);
    let output = report[2]["output"].as_str().unwrap();
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(lines[0], "Error: boom", "an error as its stack: {output}");
    assert!(lines[1].trim_start().starts_with("at ") && lines[1].contains("t.test.ts:12"), "{output}");
    assert!(output.contains("\nAssertion failed one is not two\n") && !output.contains("never shown"), "{output}");
    assert!(output.ends_with("MSH|^~\\&|A [Function (anonymous)] [Function named]\n"), "{output}");
    assert_eq!(report[2]["ok"], false);
    assert_eq!(isolate.take_console(), "", "all taken");

    // Loading that fails keeps what it wrote until then.
    std::fs::write(&test_file, "console.log(\"before\");\nthrow new Error(\"no\");\n").unwrap();
    let failed = match rt.block_on(Isolate::tests(&[&test_file], "{}", DEFAULT_FORMATS)) {
        Err(failed) => failed,
        Ok(_) => panic!("the file throws"),
    };
    assert_eq!(failed.output, "before\n");
    assert!(format!("{failed}").contains("no"), "{failed}");
}

/// While a debugger is attached nothing is stopped for time (a call paused at a breakpoint would
/// be, the moment it went on); once it detaches, a call still running has its whole budget from
/// then, and is stopped as any runaway.
#[test]
fn a_debugger_turns_the_time_limit_off_until_it_detaches() {
    let dir = project(&[
        (
            "busy/t.ts",
            "export function transform(m: unknown) {\n  const end = Date.now() + 700;\n  while (Date.now() < end) {}\n  return m;\n}\n",
        ),
        ("loop/t.ts", "export function transform(m: unknown) {\n  while (true) {}\n}\n"),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host();
    let limit = Duration::from_millis(200);
    let busy = rt.block_on(host.add_interface_with(&dir.path().join("busy/t.ts"), DEFAULT_FORMATS, limit)).unwrap();
    let endless = rt.block_on(host.add_interface_with(&dir.path().join("loop/t.ts"), DEFAULT_FORMATS, limit)).unwrap();
    let switch = host.debug_switch();

    assert!(matches!(runaway(rt.block_on(host.transform_with(busy, ADT))).cause, Cause::Timeout(_)), "no debugger");
    switch.attached();
    assert!(switch.is_attached());
    assert!(rt.block_on(host.transform_with(busy, ADT)).unwrap().is_some(), "700 ms over a 200 ms limit, attached");

    let detach = switch.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        detach.detached();
    });
    let start = Instant::now();
    let stopped = runaway(rt.block_on(host.transform_with(endless, ADT)));
    let took = start.elapsed();
    assert!(matches!(stopped.cause, Cause::Timeout(_)));
    assert!(
        took >= Duration::from_millis(650) && took < Duration::from_secs(3),
        "detached at 500 ms + 200 ms: {took:?}"
    );
    assert!(!switch.is_attached());
}

/// A writer for a test's tracing subscriber: everything written, kept.
#[derive(Clone, Default)]
struct Written(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Written {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Written {
    fn take(&self) -> String {
        String::from_utf8(std::mem::take(&mut *self.0.lock().unwrap())).unwrap()
    }
}

/// In the engine, `console` lines go to its log (target `script`) at their level, with the place
/// relative to the project, and the environment's `console:` keeps the lower ones out.
#[test]
fn console_lines_go_to_the_log_at_the_environment_s_level() {
    use ductus_core::{ConsoleLevel, console::Consoles};
    use std::sync::Arc;
    let dir = project(&[(
        "interfaces/x/t.ts",
        "export function transform(m: unknown) {\n  console.debug(\"d\", 1);\n  console.log(\"l\", 2);\n  console.error(\"e\", 3);\n  return m;\n}\n",
    )]);
    let written = Written::default();
    let log = written.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .without_time()
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(move || log.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let rt = rt();
        let _guard = rt.enter();
        let mut isolate = rt.block_on(Isolate::interface(&dir.path().join("interfaces/x/t.ts"))).unwrap();
        let mut lines = |level| {
            isolate.console_to_log(dir.path(), Arc::new(Consoles::new(level)));
            rt.block_on(isolate.transform(ADT)).unwrap();
            // Only the code's lines: loading the SDK the first time also logs (swc, at debug).
            let text = written.take();
            text.lines()
                .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|l| l.contains(" script: "))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            lines(ConsoleLevel::Debug),
            [
                "DEBUG script: d 1 at=interfaces/x/t.ts:2:11",
                "INFO script: l 2 at=interfaces/x/t.ts:3:11",
                "WARN script: e 3 at=interfaces/x/t.ts:4:11"
            ]
        );
        assert_eq!(lines(ConsoleLevel::Info).len(), 2);
        assert_eq!(lines(ConsoleLevel::Warn), ["WARN script: e 3 at=interfaces/x/t.ts:4:11"]);
        assert!(lines(ConsoleLevel::Off).is_empty());
    });
}

/// One interface's own level for a while (`ductus console`, 0.9.5) on a thread it shares: its
/// lines alone, from a library both import and after an `await` while the other's code ran too.
#[test]
fn an_interface_s_own_console_level_takes_only_its_lines() {
    use ductus_core::{ConsoleLevel, console::Consoles, console::Momentary};
    use ductus_script::Call;
    let code = |who: &str| {
        format!(
            "import {{ say }} from \"../../lib/say.ts\";\nexport async function transform(m: unknown) {{\n  say(\"{who} before\");\n  for (let i = 0; i < 5; i++) await Promise.resolve();\n  say(\"{who} after\");\n  return m;\n}}\n"
        )
    };
    let (a, b) = (code("a"), code("b"));
    let dir = project(&[
        ("lib/say.ts", "export function say(text: string) { console.debug(text); }\n"),
        ("interfaces/a/t.ts", &a),
        ("interfaces/b/t.ts", &b),
    ]);
    let written = Written::default();
    let log = written.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .without_time()
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(move || log.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let rt = rt();
        let _guard = rt.enter();
        let consoles = std::sync::Arc::new(Consoles::new(ConsoleLevel::Warn));
        let mut host = Isolate::host();
        host.console_to_log(dir.path(), consoles.clone());
        let mut add = |name: &str| {
            let id = rt.block_on(host.add_interface(&dir.path().join(format!("interfaces/{name}/t.ts")))).unwrap();
            host.name_interface(id, name);
            id
        };
        let (a, b) = (add("a"), add("b"));
        let mut lines = || {
            // Both calls begun before either goes on: their continuations run mixed.
            written.take();
            let mut begin = |id| match host.begin(id, ADT).unwrap() {
                Call::Pending(p) => p,
                Call::Done(_) => panic!("async"),
            };
            let (one, two) = (begin(a), begin(b));
            rt.block_on(std::future::poll_fn(|cx| host.poll_event_loop(cx))).unwrap();
            rt.block_on(async { (one.await.unwrap(), two.await.unwrap()) });
            let text = written.take();
            text.lines()
                .filter(|l| l.contains(" script: "))
                .map(|l| l.split("script: ").nth(1).unwrap().split(" at=").next().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert!(lines().is_empty());
        consoles.set("a", Momentary::new(ConsoleLevel::Debug, Duration::from_secs(60), "ann", None));
        assert_eq!(lines(), ["a before", "a after"]);
        consoles.end("a");
        assert!(lines().is_empty());
    });
}

fn runaway(result: anyhow::Result<Option<String>>) -> Runaway {
    match result {
        Err(e) => *e.downcast_ref::<Runaway>().unwrap_or_else(|| panic!("not a runaway: {e:#}")),
        Ok(out) => panic!("expected a runaway, got {out:?}"),
    }
}

const SPIN: Duration = Duration::from_millis(200);

/// An endless loop in one interface of a shared isolate is stopped; the others keep working.
#[test]
fn endless_loops_are_stopped_and_the_isolate_keeps_working() {
    let dir = project(&[
        ("spin/transform.ts", "export function transform(m: unknown) { while (true) {} }"),
        ("ok/transform.ts", "export function transform(m: unknown) { return m; }"),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host();
    let spin =
        rt.block_on(host.add_interface_with(&dir.path().join("spin/transform.ts"), DEFAULT_FORMATS, SPIN)).unwrap();
    let ok = rt.block_on(host.add_interface(&dir.path().join("ok/transform.ts"))).unwrap();
    for _ in 0..3 {
        let start = Instant::now();
        let stopped = runaway(rt.block_on(host.transform_with(spin, ADT)));
        assert_eq!(stopped, Runaway { interface: Some(spin), cause: Cause::Timeout(SPIN) });
        assert!(start.elapsed() < SPIN * 3, "took {:?}", start.elapsed());
        assert_eq!(rt.block_on(host.transform_with(ok, ADT)).unwrap().as_deref(), Some(ADT));
    }
    let message = Runaway { interface: Some(spin), cause: Cause::Timeout(SPIN) }.to_string();
    assert!(message.contains("200ms timeout"), "{message}");
}

/// Key functions (0.7.7.3): each answers the decoded message's key; one that throws says why, one
/// that loops is stopped within `KEY_TIMEOUT` and the others go on; a missing export doesn't load.
#[test]
fn key_functions_answer_keys_and_are_stopped_when_they_loop() {
    let dir = project(&[
        (
            "a/key.ts",
            "import type { Message } from \"@ductus/sdk\";\nexport function key(msg: Message) { return msg.get(\"PID-3.1\"); }\nexport function facility(msg: Message) { if (msg.get(\"MSH-4\") === \"\") throw new Error(\"no facility\"); return msg.get(\"MSH-4\"); }\n",
        ),
        (
            "b/key.ts",
            "export function key(m: unknown) { while (true) {} }\nexport async function late(m: unknown) { return \"1\"; }\n",
        ),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host();
    let a = dir.path().join("a/key.ts");
    let b = dir.path().join("b/key.ts");
    fn f<'a>(module: &'a Path, name: &'a str) -> Function<'a> {
        Function { module, name, formats: DEFAULT_FORMATS }
    }
    let (_, a_ids) = rt.block_on(host.add_keys(&[f(&a, "key"), f(&a, "facility")])).unwrap();
    let (spin, b_ids) = rt.block_on(host.add_keys(&[f(&b, "key"), f(&b, "late")])).unwrap();
    assert_eq!(host.call_key(a_ids[0], ADT).unwrap(), "123456");
    assert_eq!(host.call_key(a_ids[1], ADT).unwrap(), "HOSP");
    let no_facility = ADT.replace("EPIC|HOSP|", "EPIC||");
    let thrown = format!("{:#}", host.call_key(a_ids[1], &no_facility).unwrap_err());
    assert!(thrown.contains("Error: no facility") && thrown.contains("a/key.ts"), "{thrown}");
    let promised = format!("{:#}", host.call_key(b_ids[1], ADT).unwrap_err());
    assert!(promised.contains("returned a promise"), "{promised}");
    for _ in 0..2 {
        let start = Instant::now();
        let stopped = runaway(host.call_key(b_ids[0], ADT).map(Some));
        assert_eq!(stopped, Runaway { interface: Some(spin), cause: Cause::Timeout(ductus_script::KEY_TIMEOUT) });
        assert!(start.elapsed() < Duration::from_millis(500), "took {:?}", start.elapsed());
        assert_eq!(host.call_key(a_ids[0], ADT).unwrap(), "123456", "the others go on");
    }
    let missing = format!("{:#}", rt.block_on(host.add_keys(&[f(&a, "mrn")])).unwrap_err());
    assert!(missing.contains("must export a function named `mrn`"), "{missing}");
}

/// A loop after an `await` runs in the event loop: the stack still tells whose it was, and
/// the event loop works afterwards.
#[test]
fn endless_loops_after_await_are_stopped_and_attributed() {
    let dir = project(&[
        (
            "spin/transform.ts",
            r#"import { db, type Message } from "@ductus/sdk";
export async function transform(msg: Message) { await db("patients").query("SELECT 1", ["x"]); while (true) {} }"#,
        ),
        ("ok/transform.ts", &LOOKUP.replace("RESOURCE", "patients")),
        // A shared module resumed after an await: no interface's file on the stack.
        (
            "lib/spin.ts",
            r#"import { db } from "@ductus/sdk";
export async function spin() { await db("patients").query("SELECT 1", ["x"]); while (true) {} }"#,
        ),
        (
            "lib-user/transform.ts",
            r#"import { spin } from "../lib/spin.ts";
export async function transform(m: unknown) { await spin(); return m; }"#,
        ),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host_with(Some(std::rc::Rc::new(FakeServices)));
    let mut load =
        |name: &str| rt.block_on(host.add_interface_with(&dir.path().join(name), DEFAULT_FORMATS, SPIN)).unwrap();
    let (spin, ok, lib_user) = (load("spin/transform.ts"), load("ok/transform.ts"), load("lib-user/transform.ts"));

    assert_eq!(
        runaway(rt.block_on(host.transform_with(spin, ADT))),
        Runaway { interface: Some(spin), cause: Cause::Timeout(SPIN) }
    );
    let out = rt.block_on(host.transform_with(ok, ADT)).unwrap().unwrap();
    assert!(out.ends_with("ZLK|SMITH|FACILITY-A\r"), "{out}");
    assert_eq!(runaway(rt.block_on(host.transform_with(lib_user, ADT))).interface, None);
    assert!(rt.block_on(host.transform_with(ok, ADT)).is_ok());

    // The event loop starts with the shortest budget on the isolate (200ms), but code of an
    // interface allowed longer gets its own budget.
    let slow = project(&[(
        "slow/transform.ts",
        r#"import { db } from "@ductus/sdk";
export async function transform(m: unknown) {
  await db("patients").query("SELECT 1", ["x"]);
  const end = Date.now() + 600; while (Date.now() < end) {}
  return m;
}"#,
    )]);
    let slow_path = slow.path().join("slow/transform.ts");
    let slow = rt.block_on(host.add_interface_with(&slow_path, DEFAULT_FORMATS, Duration::from_secs(2))).unwrap();
    assert_eq!(rt.block_on(host.transform_with(slow, ADT)).unwrap().as_deref(), Some(ADT));
}

/// Using up the heap stops the code that was allocating, not the process.
#[test]
fn heap_exhaustion_is_stopped() {
    let dir = project(&[
        (
            "hog/transform.ts",
            "export function transform(m: unknown) { const a: number[][] = []; while (true) a.push(new Array(10000).fill(1)); }",
        ),
        ("ok/transform.ts", "export function transform(m: unknown) { return m; }"),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::new(None, 64);
    let long = Duration::from_secs(60);
    let hog =
        rt.block_on(host.add_interface_with(&dir.path().join("hog/transform.ts"), DEFAULT_FORMATS, long)).unwrap();
    let ok = rt.block_on(host.add_interface(&dir.path().join("ok/transform.ts"))).unwrap();
    for _ in 0..2 {
        assert_eq!(
            runaway(rt.block_on(host.transform_with(hog, ADT))),
            Runaway { interface: Some(hog), cause: Cause::Heap(64) }
        );
        assert_eq!(rt.block_on(host.transform_with(ok, ADT)).unwrap().as_deref(), Some(ADT));
    }
}

/// What "keeps" (`old_live`) does with only V8's own collections, in "hours" of 50,000 messages:
/// a transform that makes only garbage, and one that keeps a `Map` entry per message (a 40-
/// character key and a number: the leak the advice is about). The numbers behind `heap_trend`'s
/// thresholds and the nuance "Short-lived objects are cheap". `cargo test --release -p
/// ductus-script --test script what_keeps_does_per_hour -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn what_keeps_does_per_hour() {
    let reshape =
        "m.add('ZTX', [String(m.get('PID-5')).toUpperCase(), String(m.get('MSH-10')), new Date().toISOString()]);";
    let head = "import type { Message } from '@ductus/sdk';";
    let garbage = format!("{head} export function transform(m: Message) {{ {reshape} return m; }}");
    let keeps = format!(
        "{head} const seen = new Map<string, number>(); let n = 0; export function transform(m: Message) {{ {reshape} seen.set(`MSG${{String(n++).padStart(36, '0')}}`, Date.now()); return m; }}"
    );
    let dir = project(&[("garbage/transform.ts", &garbage), ("keeps/transform.ts", &keeps)]);
    let rt = rt();
    let _guard = rt.enter();
    for name in ["garbage", "keeps"] {
        let mut host = Isolate::host();
        let watch = host.heap_watch();
        let id = rt.block_on(host.add_interface(&dir.path().join(format!("{name}/transform.ts")))).unwrap();
        let mut last = watch.read();
        let started = std::time::Instant::now();
        let mut line = String::new();
        for hour in 0..8 {
            for _ in 0..50_000 {
                rt.block_on(host.transform_with(id, ADT)).unwrap();
            }
            let h = watch.read();
            let major = ductus_script::GcKind::Major as usize;
            line += &format!(
                "\n  hour {hour}: keeps {:.2} MB ({:+.0} KB), {} full collections, {} MB allocated",
                h.old_live as f64 / 1048576.0,
                (h.old_live as f64 - last.old_live as f64) / 1024.0,
                h.collections[major] - last.collections[major],
                (h.allocated - last.allocated) >> 20,
            );
            last = h;
        }
        println!("{name} ({:.1} s):{line}", started.elapsed().as_secs_f64());
    }
}

/// The heap watch (`Isolate::heap_watch`, V8's GC callbacks): collections counted by kind with
/// their pauses, the heap as of the last one, readable from another thread; and the old generation
/// after a full collection grows with what code keeps, not with what it only allocates.
#[test]
fn the_heap_watch_counts_collections_and_sees_what_code_keeps() {
    let dir = project(&[
        (
            "churn/transform.ts",
            "export function transform(m: string) { let n = 0; for (let i = 0; i < 200; i++) n += [i, String(i), { i }].length; return n > 0 ? m : ''; }",
        ),
        (
            "keep/transform.ts",
            "const kept: string[] = []; export function transform(m: string) { kept.push(m + kept.length); return m; }",
        ),
    ]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host();
    let watch = host.heap_watch();
    let made = watch.read();
    assert!(made.used > 0 && made.total >= made.used, "{made:?}");
    assert_eq!(made.limit >> 20, ductus_script::DEFAULT_HEAP_MB as u64, "{made:?}");
    let churn = rt.block_on(host.add_interface(&dir.path().join("churn/transform.ts"))).unwrap();
    let keep = rt.block_on(host.add_interface(&dir.path().join("keep/transform.ts"))).unwrap();
    let run = |host: &mut Isolate, id, times| {
        for _ in 0..times {
            assert_eq!(rt.block_on(host.transform_with(id, ADT)).unwrap().as_deref(), Some(ADT));
        }
    };

    run(&mut host, churn, 3_000);
    let churned = watch.read();
    let minor = ductus_script::GcKind::Minor as usize;
    let major = ductus_script::GcKind::Major as usize;
    assert!(churned.collections[minor] > made.collections[minor], "garbage gets collected: {churned:?}");
    assert!(churned.pause_nanos[minor] > made.pause_nanos[minor], "{churned:?}");
    assert!(churned.allocated > made.allocated + (1 << 20), "{churned:?}");

    host.heap_used_collected(); // a full collection
    let before = watch.read();
    assert!(before.collections[major] > churned.collections[major], "{before:?}");
    assert!(before.old_live > 0, "{before:?}");

    run(&mut host, churn, 20_000);
    host.heap_used_collected();
    let after_churn = watch.read();
    run(&mut host, keep, 20_000);
    host.heap_used_collected();
    let after_keep = watch.read();
    let grew = |a: &ductus_script::Heap, b: &ductus_script::Heap| b.old_live.saturating_sub(a.old_live);
    assert!(grew(&before, &after_churn) < 512 << 10, "only garbage: {before:?} -> {after_churn:?}");
    // 20,000 strings of ~95 characters kept, and the array holding them.
    assert!(grew(&after_churn, &after_keep) > 2 << 20, "kept: {after_churn:?} -> {after_keep:?}");

    // Other threads read it without the isolate's.
    let elsewhere = std::thread::spawn(move || watch.read()).join().unwrap();
    assert_eq!(elsewhere, after_keep);
}

#[test]
fn endless_loops_while_loading_are_reported() {
    let dir = project(&[("transform.ts", "while (true) {}\nexport function transform(m: unknown) { return m; }")]);
    let rt = rt();
    let _guard = rt.enter();
    let mut host = Isolate::host();
    let err = rt.block_on(host.add_interface_with(&dir.path().join("transform.ts"), DEFAULT_FORMATS, SPIN));
    let err = err.unwrap_err();
    // Typed, so an engine loading into a live isolate knows the calls in flight there are lost.
    assert!(err.downcast_ref::<ductus_script::LoadRanAway>().is_some(), "{err:#}");
    let err = format!("{err:#}");
    assert!(err.contains("loading the module") && err.contains("200ms timeout"), "{err}");
}

#[test]
fn missing_transform_export_is_reported() {
    let dir = project(&[("transform.ts", "export const nope = 1;")]);
    let rt = rt();
    let _guard = rt.enter();
    let err = rt.block_on(Isolate::interface(&dir.path().join("transform.ts"))).err().unwrap().to_string();
    assert!(err.contains("must export a function named `transform`"), "{err}");
}

#[test]
fn remote_imports_are_refused() {
    let dir = project(&[(
        "transform.ts",
        "import { x } from \"https://example.com/x.ts\";\nexport function transform(m: unknown) { return x(m); }",
    )]);
    let rt = rt();
    let _guard = rt.enter();
    let err = rt.block_on(Isolate::interface(&dir.path().join("transform.ts"))).err().unwrap().to_string();
    assert!(err.contains("not allowed"), "{err}");
}

/// TypeScript 7's `tsc` (`scripts/dev/tsc.sh` puts it where tests find it), on files on disk with
/// the SDK's typings: the SDK's HL7 types catch a mapping mistake at its line.
#[test]
fn type_check_catches_mapping_mistakes() {
    let rt = rt();
    let _guard = rt.enter();
    let types = rt.block_on(Isolate::generate_types()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut files = std::collections::BTreeMap::new();
    files.insert(
        "good.ts".to_string(),
        r#"import type { Message } from "@ductus/sdk";
export function transform(msg: Message) {
  if (msg.PID[8] === "F") msg.PID[5][1] = msg.PID[5][1].toUpperCase();
  for (const obx of msg.OBX) obx[5][1] = obx[5][1].trim();
  msg.PID[3] = "123^^^MRN";
  msg.ZPI[1].value;
  return msg;
}"#
        .to_string(),
    );
    files.insert(
        "lib/bad.ts".to_string(),
        r#"import type { Message } from "@ductus/sdk";
import { helper } from "./helper.ts";
export function transform(msg: Message) {
  const last: number = msg.PID[5][1];
  msg.PID[5][1].toUpperCasee();
  return helper(msg);
}"#
        .to_string(),
    );
    files.insert("lib/helper.ts".to_string(), "export const helper = <T>(m: T): T => m;\n".to_string());
    let key = |name: &str| ductus_runtime_key(&dir.path().join(name));
    let mut paths = Vec::new();
    for (name, text) in &files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        paths.push(key(name));
    }

    let tsc = ductus_script::tsc::Tsc::find().unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(tsc.version().unwrap(), ductus_script::tsc::TSC_VERSION);
    let typings = key(".ductus/types/ductus-sdk.d.ts");
    let diagnostics = tsc.check(&paths, &types, &typings).unwrap();
    let bad = key("lib/bad.ts");
    let errors: Vec<_> = diagnostics.iter().filter(|d| d.is_error()).collect();
    assert!(errors.iter().all(|d| d.file.as_deref() == Some(bad.as_str())), "unexpected errors: {errors:#?}");
    assert!(
        errors.iter().any(|d| (d.line, d.column) == (4, 9) && d.message.contains("not assignable to type 'number'")),
        "{errors:#?}"
    );
    assert!(errors.iter().any(|d| d.line == 5 && d.message.contains("toUpperCasee")), "{errors:#?}");
    assert_eq!(errors.len(), 2, "{errors:#?}");

    // Nothing wrong: nothing said. And the folder was only read.
    let good: Vec<String> = paths.iter().filter(|p| !p.ends_with("bad.ts")).cloned().collect();
    assert!(tsc.check(&good, &types, &typings).unwrap().is_empty());
    assert!(!dir.path().join("tsconfig.json").exists() && !dir.path().join(".ductus").exists());

    // A broken compiler is an error, not "no errors".
    let fake = ductus_script::tsc::Tsc { path: dir.path().join("lib/helper.ts") };
    assert!(fake.check(&good, &types, &typings).is_err());
}

/// The project's keys: absolute, `/` (ductus_runtime::project::key).
fn ductus_runtime_key(path: &std::path::Path) -> String {
    std::path::absolute(path).unwrap().to_string_lossy().replace('\\', "/")
}

#[test]
fn validate_warns_about_shared_pool_state() {
    let rt = rt();
    let _guard = rt.enter();
    let mut files = std::collections::BTreeMap::new();
    files.insert("/p/.ductus/types/ductus-sdk.d.ts".to_string(), rt.block_on(Isolate::generate_types()).unwrap());
    files.insert(
        "/p/interfaces/a/transform.ts".to_string(),
        r#"import type { Message } from "@ductus/sdk";
let seen = 0;
export function transform(msg: Message) {
  seen++;
  (globalThis as any).lastMrn = msg.PID[3][1];
  (String.prototype as any).shout = function () { return this.toUpperCase(); };
  Object.assign(globalThis, { x: 1 });
  return msg;
}"#
        .to_string(),
    );
    files.insert(
        "/p/lib/shared.ts".to_string(),
        "let cache = new Map();\nconst ok = 1;\nexport { cache, ok };".to_string(),
    );

    let d = ductus_script::analyze_syntax(&files, &["/p/lib/shared.ts".to_string()], true).diagnostics;
    let lint = |code: u32| {
        d.iter().filter(move |x| x.code == code).map(|x| (x.file.clone().unwrap(), x.line)).collect::<Vec<_>>()
    };
    let a = "/p/interfaces/a/transform.ts".to_string();
    assert_eq!(lint(90001), vec![(a.clone(), 5), (a.clone(), 7)], "{d:#?}");
    assert_eq!(lint(90002), vec![(a.clone(), 6)], "{d:#?}");
    // Module-level `let` inside an interface is private (fine); in a shared module it's flagged.
    assert_eq!(lint(90003), vec![("/p/lib/shared.ts".to_string(), 1)], "{d:#?}");
    assert!(d.iter().all(|x| !x.is_error()), "lints are warnings: {d:#?}");
}

/// What shared files declare, who imports it by which way, and a use of a deprecated one.
#[test]
fn shared_exports_are_followed_to_who_imports_them() {
    let codes = r#"import { api } from "@ductus/sdk";
/** Lab codes. */
export const CODES: Record<string, string> = { A: "1" };
/**
 * The old way.
 * @deprecated use `translateCode`,
 *   which takes a default
 * @param code the sender's
 */
export function translate(code: string): string { return translateCode(code, ""); }
export const translateCode = async <T>(code: string,
    fallback = "x"): Promise<string> => CODES[code] ?? fallback;
/** @deprecated */
export default function old() {}
export type Code = string;
export const loose = 1;
/* @deprecated not a doc comment */
export const plain = api;
export class Kept {}
export const first = 1, second = first;
const shape = { loose } as { loose: typeof loose; kept?: Kept };
"#;
    let files: std::collections::BTreeMap<String, String> = [
        ("/p/lib/codes.ts", codes),
        ("/p/lib/index.ts", "export { translate as t } from \"./codes.ts\";\nexport * from \"./codes.ts\";\n"),
        (
            "/p/interfaces/a/transform.ts",
            "import old, { translateCode, type Code } from \"../../lib/codes.ts\";\nimport { t, t as again } from \"../../lib/index.ts\";\n",
        ),
        ("/p/interfaces/b/transform.ts", "import * as lib from \"../../lib/index.ts\";\nexport const f = () => lib.translate(\"A\") + lib.CODES.A;\n"),
        ("/p/interfaces/b/transform.test.ts", "import { translate } from \"../../lib/codes.ts\";\n"),
        (
            "/p/interfaces/d/transform.ts",
            "import * as lib from \"../../lib/index.ts\";\nexport const f = (k: keyof typeof lib) => lib[k];\n",
        ),
        ("/p/interfaces/c/transform.ts", "const lib = await import(\"../../lib/codes.ts\");\n"),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .into();
    let shared = ["/p/lib/codes.ts".to_string(), "/p/lib/index.ts".to_string()];
    let a = ductus_script::analyze_syntax(&files, &shared, true);
    let exports: Vec<_> = a
        .shared_exports
        .iter()
        .map(|e| (e.name.as_str(), e.line, e.deprecated.as_deref(), e.shape.as_deref(), e.inside))
        .collect();
    assert_eq!(
        exports,
        [
            ("CODES", 3, None, Some("Record<string, string>"), true),
            (
                "translate",
                10,
                Some("use `translateCode`, which takes a default"),
                Some("(code: string): string"),
                false
            ),
            ("translateCode", 11, None, Some("async <T>(code: string, fallback = \"x\"): Promise<string>"), true),
            ("default", 14, Some(""), Some("()"), false),
            ("loose", 16, None, None, true),
            ("plain", 18, None, None, false),
            ("Kept", 19, None, None, true),
            ("first", 20, None, None, true),
            ("second", 20, None, None, false),
        ],
        "declared there, once, and used by the rest of the file or not: a type isn't one, and index.ts only passes them on"
    );
    let uses = |file: &str| -> Vec<(u32, String, String)> {
        let of = a.export_uses.iter().filter(|u| u.file.ends_with(file));
        let of = of.inspect(|u| assert_eq!(u.passed_on, file == "index.ts", "{u:?}"));
        of.map(|u| (u.line, u.module.replace("/p/lib/", ""), u.name.clone())).collect()
    };
    let use_of = |line: u32, module: &str, name: &str| (line, module.to_string(), name.to_string());
    assert_eq!(uses("index.ts"), [use_of(1, "codes.ts", "translate"), use_of(2, "codes.ts", "*")]);
    assert_eq!(
        uses("a/transform.ts"),
        [use_of(1, "codes.ts", "default"), use_of(1, "codes.ts", "translateCode"), use_of(2, "codes.ts", "translate")]
    );
    assert_eq!(
        uses("b/transform.ts"),
        [use_of(2, "codes.ts", "translate"), use_of(2, "codes.ts", "CODES")],
        "a namespace is the names read from it"
    );
    assert_eq!(uses("d/transform.ts"), [use_of(2, "index.ts", "*")], "unless it's handed on whole");
    assert_eq!(uses("c/transform.ts"), [use_of(1, "codes.ts", "*")]);

    let warned: Vec<(String, u32, String)> = a
        .diagnostics
        .iter()
        .filter(|d| d.code == 90006)
        .map(|d| (d.file.clone().unwrap().replace("/p/", ""), d.line, d.message.clone()))
        .collect();
    let says = "`translate` is deprecated: use `translateCode`, which takes a default";
    assert_eq!(
        warned,
        [
            ("interfaces/a/transform.ts".to_string(), 1, "`default` is deprecated".to_string()),
            ("interfaces/a/transform.ts".to_string(), 2, says.to_string()),
            ("interfaces/b/transform.ts".to_string(), 2, says.to_string()),
        ],
        "once per file, never in a test or where a shared file passes it on"
    );
}

#[test]
fn finds_the_resources_code_names_through_imports() {
    let rt = rt();
    let _guard = rt.enter();
    let mut files = std::collections::BTreeMap::new();
    files.insert("/p/.ductus/types/ductus-sdk.d.ts".to_string(), rt.block_on(Isolate::generate_types()).unwrap());
    let a = "/p/interfaces/a/transform.ts";
    files.insert(
        a.to_string(),
        r#"import { db as database, type Message } from "@ductus/sdk";
import * as sdk from "@ductus/sdk";
import { lookup } from "../../lib/lookups.ts";
export async function transform(msg: Message) {
  await database("patient_db").query("SELECT 1");
  await sdk.api(`empi`).get("/x");
  const name = "billing";
  await sdk.db(name).query("SELECT 1");
  return lookup(msg);
}"#
        .to_string(),
    );
    files.insert(
        "/p/lib/lookups.ts".to_string(),
        // `toString` is no resource function, though `"toString" in {}` is true.
        r#"import { api, type Message } from "@ductus/sdk";
export async function lookup(msg: Message) { await api("provider_api").get("/p"); msg.toString(); return msg; }"#
            .to_string(),
    );
    // Its own `db` isn't the SDK's; and a test file isn't imported by the interface.
    let b = "/p/interfaces/b/transform.ts";
    files.insert(
        b.to_string(),
        r#"const db = (name: string) => name;
export function transform(m: string) { db("not_a_resource"); return m; }"#
            .to_string(),
    );
    files.insert(
        "/p/interfaces/b/transform.test.ts".to_string(),
        r#"import { db } from "@ductus/sdk";
import { transform } from "./transform.ts";
db("test_only"); transform("x");"#
            .to_string(),
    );

    let analysis = ductus_script::analyze_syntax(&files, &[], true);
    let names = |entry: &str| {
        analysis.references_from(entry).iter().map(|r| format!("{} {}", r.kind, r.name)).collect::<Vec<_>>()
    };
    assert_eq!(names(a), ["api empi", "api provider_api", "db patient_db"]);
    assert!(names(b).is_empty(), "{:?}", names(b));
    let dynamic: Vec<_> =
        analysis.diagnostics.iter().filter(|d| d.code == 90004).map(|d| (d.line, d.is_error())).collect();
    assert_eq!(dynamic, [(8, false)], "a name that isn't written out is a warning: {:#?}", analysis.diagnostics);
    assert!(analysis.diagnostics.iter().all(|d| !d.is_error()), "{:#?}", analysis.diagnostics);

    // Without diagnostics: the same references.
    let quick = ductus_script::analyze_syntax(&files, &[], false);
    assert!(quick.diagnostics.is_empty());
    assert_eq!(quick.references, analysis.references);
}

/// The analysis follows names as a type checker would (0.7.9.1, read from the syntax): the SDK's
/// functions through aliases, namespaces and a shared file's re-exports; a local name that shadows
/// one isn't it; the global `console` only; exports followed to where they're declared; async by
/// `async` or a declared promise type; what an exported function waits for.
#[test]
fn the_analysis_follows_names_through_imports_and_re_exports() {
    let files: std::collections::BTreeMap<String, String> = [
        (
            "/p/lib/sdk.ts",
            "export { db, fetch as get } from \"@ductus/sdk\";\nexport * as sdk from \"@ductus/sdk\";\nexport * from \"./more.ts\";\n",
        ),
        ("/p/lib/more.ts", "export function helper(m: string) {\n  return m;\n}\nexport const later = 1;\n"),
        (
            "/p/interfaces/a/t.ts",
            r#"import { db as store, get, sdk } from "../../lib/sdk.ts";
import * as lib from "../../lib/sdk.ts";
console.log("loaded");
export async function transform(m: string) {
  await store("one").query("SELECT 1");
  sdk.api("two");
  lib.sdk["db"]("three");
  get("https://x");
  return m;
}
export function shadowed(store: (n: string) => void, console: { log(s: string): void }) {
  store("not_a_resource");
  console.log("a parameter, not the global");
}
export const later = (): Promise<string> => Promise.resolve("");
export const plain = (m: string) => {
  lib.db("four");
  return m;
};
export { helper as toLab } from "../../lib/sdk.ts";
export default function main() {}
"#,
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let a = "/p/interfaces/a/t.ts";
    let analysis = ductus_script::analyze_syntax(&files, &["/p/lib/sdk.ts".into(), "/p/lib/more.ts".into()], true);

    let names: Vec<_> =
        analysis.references.iter().map(|r| format!("{}:{} {} {}", r.line, r.column, r.kind, r.name)).collect();
    assert_eq!(names, ["5:9 db one", "6:3 api two", "7:3 db three", "17:3 db four"]);
    assert_eq!(analysis.imports[a], ["/p/lib/sdk.ts"]);
    assert_eq!(analysis.imports["/p/lib/sdk.ts"], ["/p/lib/more.ts"]);
    assert!(analysis.diagnostics.is_empty(), "{:#?}", analysis.diagnostics);

    let console: Vec<_> = analysis.console.iter().map(|c| (c.line, c.method.as_str(), c.top_level)).collect();
    assert_eq!(console, [(3, "log", true)], "the parameter named console isn't the global");

    let export = |name: &str| analysis.exports.iter().find(|e| e.module == a && e.name == name).unwrap();
    let t = export("transform");
    assert!(t.r#async);
    let waits: Vec<_> = t.waits.iter().map(|w| format!("{}:{} {}", w.line, w.column, w.what)).collect();
    assert_eq!(waits, ["5:3 await", "5:9 db()", "6:3 api()", "7:3 db()", "8:3 fetch()"]);
    assert!(export("later").r#async, "a declared Promise return type");
    assert!(!export("plain").r#async);
    assert_eq!(export("plain").waits.iter().map(|w| w.what.as_str()).collect::<Vec<_>>(), ["db()"]);
    let to_lab = export("toLab");
    assert_eq!((to_lab.file.as_str(), to_lab.line, to_lab.column), ("/p/lib/more.ts", 1, 17));
    assert_eq!((export("default").line, export("default").column), (21, 25), "the default function's name");
    // A shared file passes on what `export *` brings it; the SDK's re-exports have no place here.
    let shared: Vec<_> =
        analysis.exports.iter().filter(|e| e.module == "/p/lib/sdk.ts").map(|e| e.name.as_str()).collect();
    assert_eq!(shared, ["helper", "later"]);
}

#[test]
fn generates_typings_with_field_docs() {
    let rt = rt();
    let _guard = rt.enter();
    let types = rt.block_on(Isolate::generate_types()).unwrap();
    assert!(types.contains("declare module \"@ductus/sdk\""));
    assert!(types.contains("/** PID-3 Patient Identifier List (CX) */"));
    assert!(types.contains("get 3(): CX;"));
    assert!(types.contains("/** CX.1 ID Number (ST) */"));
    assert!(types.contains("/** PID-8 Administrative Sex (IS) */\n    8: string;"));
}
