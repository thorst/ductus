//! Project commands: `types`, `test`, `validate`, `ports`, `secret`.

use anyhow::{Context, Result, bail};
use ductus_core::{Environment, InterfaceConfig};
use ductus_script::{Isolate, Runaway};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::findings::{Finding, Place, Report, Severity, Use};
use ductus_runtime::project::{TYPES_FILE, code_references, files_under, key, resource_kind};
use ductus_script::errors::Root;

const TSCONFIG: &str = r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "Bundler",
    "lib": ["ES2023"],
    "strict": true,
    "noEmit": true,
    "allowImportingTsExtensions": true,
    "skipLibCheck": true,
    "types": []
  },
  "include": ["interfaces/**/*.ts", ".ductus/types/*.d.ts"]
}
"#;

/// An interface folder, loaded or not.
pub(crate) struct InterfaceDir {
    pub(crate) dir: PathBuf,
    pub(crate) config: Result<InterfaceConfig>,
}

impl InterfaceDir {
    pub(crate) fn label(&self) -> String {
        match &self.config {
            Ok(c) => c.name.clone(),
            Err(_) => self.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        }
    }
}

pub(crate) fn interface_dirs(root: &Path, env: &Environment) -> Result<Vec<InterfaceDir>> {
    let base = root.join("interfaces");
    let mut dirs: Vec<_> = std::fs::read_dir(&base)
        .with_context(|| format!("reading {}", base.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("interface.yaml").is_file())
        .collect();
    dirs.sort();
    Ok(dirs.into_iter().map(|dir| InterfaceDir { config: InterfaceConfig::load_in(&dir, env), dir }).collect())
}

fn is_test(p: &Path) -> bool {
    p.to_string_lossy().ends_with(".test.ts")
}

fn relative(root: &Path, file: &str) -> String {
    let root = key(root);
    file.strip_prefix(&root).map(|r| r.trim_start_matches('/').to_string()).unwrap_or_else(|| file.to_string())
}

/// Write `text` to `path` unless it already holds exactly that. `test` and `validate` write the
/// typings and schemas on every run, and the VS Code extension runs `validate` on every save: an
/// unchanged file rewritten would still make the editor's TypeScript server check the project again.
fn write_if_changed(path: &Path, text: &str) -> Result<()> {
    if std::fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(());
    }
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
}

/// Write the SDK typings and (if missing) a tsconfig.json, so VS Code gets IntelliSense and hover
/// docs in interface code; and the configuration files' schemas, for the same in the YAML files.
/// Files already as they should be aren't touched.
pub async fn write_types(root: &Path) -> Result<String> {
    let types = Isolate::generate_types().await?;
    let path = root.join(TYPES_FILE);
    std::fs::create_dir_all(path.parent().unwrap())?;
    write_if_changed(&path, &types)?;
    let tsconfig = root.join("tsconfig.json");
    if !tsconfig.exists() {
        std::fs::write(&tsconfig, TSCONFIG)?;
    }
    write_schemas(root)?;
    vscode_launch(root)?;
    Ok(types)
}

pub async fn types(root: &Path) -> Result<()> {
    write_types(root).await?;
    println!("wrote {} (and tsconfig.json if it was missing)", root.join(TYPES_FILE).display());
    println!("wrote {} (the configuration files' schemas)", root.join(SCHEMA_DIR).display());
    match vscode_schemas(root)? {
        Mapped::Written | Mapped::Already => println!("{VSCODE} maps them to the YAML files"),
        Mapped::Elsewhere(keys) => {
            println!("{VSCODE} already maps {} to other schemas: left as it is", keys.join(", "))
        }
        Mapped::Unreadable => println!(
            "{VSCODE} isn't plain JSON (comments?), so it wasn't changed: for completion in the YAML files, add\n  \"yaml.schemas\": {}",
            serde_json::to_string_pretty(&schema_mapping()).unwrap_or_default().replace('\n', "\n  ")
        ),
    }
    match vscode_launch(root)? {
        Mapped::Written | Mapped::Already | Mapped::Elsewhere(_) => {
            println!(
                "{LAUNCH} has \"Ductus: debug these tests\" (with a test or code file open), \"Ductus: debug this message\" (with a message file open, a fixture) and \"Ductus: debug this interface\" (`ductus dev` with the open file's interface under the debugger)"
            )
        }
        Mapped::Unreadable => println!(
            "{LAUNCH} isn't plain JSON (comments?), so it wasn't changed: to debug from VS Code, add to its configurations\n  {}",
            serde_json::to_string_pretty(&launch_configurations()).unwrap_or_default().replace('\n', "\n  ")
        ),
    }
    Ok(())
}

/// Where the configuration files' schemas go in a project.
const SCHEMA_DIR: &str = ".ductus/schema";
const VSCODE: &str = ".vscode/settings.json";

const LAUNCH: &str = ".vscode/launch.json";

/// VS Code's launch configurations: js-debug starts the command and attaches to its port
/// (`attachSimplePort`), so no extension is needed. "These tests": the open file's interface's
/// tests (`${fileDirname}`, which `--interface` takes). "This message": the open file as the
/// message, through the interface whose folder it's in (a fixture, `${file}` as both). "This
/// interface": `ductus dev` with the open file's interface under the debugger.
fn launch_configurations() -> Vec<serde_json::Value> {
    let configuration = |name: &str, args: &[&str]| {
        serde_json::json!({
            "type": "node",
            "request": "launch",
            "name": name,
            "runtimeExecutable": "ductus",
            "runtimeArgs": args,
            "attachSimplePort": 9229,
            // What it reports is ductus's own output, not console lines: show stdout and stderr.
            "console": "internalConsole",
            "outputCapture": "std",
        })
    };
    let mut dev = configuration("Ductus: debug this interface", &["dev", "--inspect", "${fileDirname}"]);
    // How long js-debug tries to attach: dev starts its Postgres first (the first run downloads
    // it), past js-debug's 10 s. Stopping the session asks dev to stop (SIGTERM), so it stops its
    // Postgres too; "forceful" (the default) would kill it and leave Postgres to the next start.
    // On Windows a console program can't be asked (`taskkill` without /F is refused): "polite"
    // there only detaches and leaves dev running, so it's killed, and the next dev stops its
    // Postgres (VS Code merges `windows` into the configuration there).
    dev["timeout"] = serde_json::json!(120_000);
    dev["killBehavior"] = serde_json::json!("polite");
    dev["windows"] = serde_json::json!({ "killBehavior": "forceful" });
    vec![
        configuration("Ductus: debug these tests", &["test", "--inspect", "--interface", "${fileDirname}"]),
        configuration("Ductus: debug this message", &["try", "${file}", "${file}", "--inspect"]),
        dev,
    ]
}

/// Add our configurations to `.vscode/launch.json` (made if missing), never replacing one of the
/// project's: a configuration with the same name is left as it is.
fn vscode_launch(root: &Path) -> Result<Mapped> {
    let path = root.join(LAUNCH);
    let mut launch = match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(serde_json::Value::Object(launch)) => launch,
            _ => return Ok(Mapped::Unreadable),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            serde_json::Map::from_iter([("version".to_string(), serde_json::json!("0.2.0"))])
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let configurations = launch.entry("configurations").or_insert_with(|| serde_json::json!([]));
    let Some(configurations) = configurations.as_array_mut() else { return Ok(Mapped::Unreadable) };
    let missing: Vec<serde_json::Value> = launch_configurations()
        .into_iter()
        .filter(|ours| !configurations.iter().any(|c| c["name"] == ours["name"]))
        .collect();
    if missing.is_empty() {
        return Ok(Mapped::Already);
    }
    configurations.extend(missing);
    std::fs::create_dir_all(path.parent().expect("a folder"))?;
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(launch))? + "\n";
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    Ok(Mapped::Written)
}

/// The schemas the installed version reads by, for editors (the binary carries them).
fn write_schemas(root: &Path) -> Result<()> {
    let dir = root.join(SCHEMA_DIR);
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    for schema in &ductus_core::schema::SCHEMAS {
        write_if_changed(&dir.join(schema.name), schema.text)?;
    }
    vscode_schemas(root).map(|_| ())
}

/// VS Code's `yaml.schemas` for the project: each schema file to the files it describes.
fn schema_mapping() -> serde_json::Value {
    let mapping: serde_json::Map<String, serde_json::Value> = ductus_core::schema::SCHEMAS
        .iter()
        .map(|s| (format!("./{SCHEMA_DIR}/{}", s.name), serde_json::json!(s.files)))
        .collect();
    serde_json::Value::Object(mapping)
}

/// What became of VS Code's settings.
enum Mapped {
    Written,
    Already,
    /// The project's settings map these file patterns to schemas of their own.
    Elsewhere(Vec<String>),
    /// Not plain JSON (VS Code allows comments): not touched.
    Unreadable,
}

/// Point VS Code's YAML extension at the schemas: `yaml.schemas` in `.vscode/settings.json`,
/// added to what's there, never replacing a mapping the project made for the same files.
fn vscode_schemas(root: &Path) -> Result<Mapped> {
    let path = root.join(VSCODE);
    let ours = schema_mapping();
    let mut settings = match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(serde_json::Value::Object(settings)) => settings,
            _ => return Ok(Mapped::Unreadable),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::Map::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let existing = settings.entry("yaml.schemas").or_insert_with(|| serde_json::json!({}));
    let Some(existing) = existing.as_object_mut() else { return Ok(Mapped::Unreadable) };
    let patterns_of = |v: &serde_json::Value| -> Vec<String> {
        match v {
            serde_json::Value::String(s) => vec![s.clone()],
            serde_json::Value::Array(a) => a.iter().filter_map(|p| p.as_str().map(String::from)).collect(),
            _ => Vec::new(),
        }
    };
    let (mut changed, mut elsewhere) = (false, Vec::new());
    for (key, patterns) in ours.as_object().expect("a map") {
        if existing.get(key) == Some(patterns) {
            continue;
        }
        let taken: Vec<String> = existing
            .iter()
            .filter(|(k, _)| *k != key)
            .flat_map(|(_, v)| patterns_of(v))
            .filter(|p| patterns_of(patterns).contains(p))
            .collect();
        if taken.is_empty() {
            existing.insert(key.clone(), patterns.clone());
            changed = true;
        } else {
            elsewhere.extend(taken);
        }
    }
    if changed {
        std::fs::create_dir_all(path.parent().expect("a folder"))?;
        let text = serde_json::to_string_pretty(&serde_json::Value::Object(settings))? + "\n";
        std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(match (changed, elsewhere.is_empty()) {
        (_, false) => Mapped::Elsewhere(elsewhere),
        (true, true) => Mapped::Written,
        (false, true) => Mapped::Already,
    })
}

/// What `ductus test` runs and how it reports.
pub struct TestOptions<'a> {
    /// Only these interfaces' tests (none: every interface's).
    pub interface: &'a [String],
    /// Only tests whose name contains this.
    pub filter: Option<&'a str>,
    /// Only tests with one of these names, exactly (`--test`; none: any name).
    pub names: &'a [String],
    /// List the tests (and where they are) without running them.
    pub list: bool,
    /// JSON Lines instead of text.
    pub json: bool,
    /// Write no editor typings (`ductus upgrade --check` runs a newer version's tests on the
    /// project as it is).
    pub read_only: bool,
    /// Under a debugger listening here (one interface's tests).
    pub inspect: Option<std::net::SocketAddr>,
    /// Each test's time limit (`--timeout`; default 5 s).
    pub timeout: std::time::Duration,
}

/// Whether `--interface` names this interface: by name, or a path inside its folder (an editor
/// passes the open file's folder, `interfaces/adt-in` or deeper).
pub(crate) fn names_interface(root: &Path, chosen: &str, iface: &InterfaceDir) -> bool {
    if chosen == iface.label() {
        return true;
    }
    if !chosen.contains(['/', '\\']) {
        return false;
    }
    let canonical = |p: &Path| std::fs::canonicalize(p).ok();
    match (canonical(&root.join(chosen)), canonical(&iface.dir)) {
        (Some(path), Some(dir)) => path.starts_with(dir),
        _ => false,
    }
}

/// The one interface `ductus test --inspect` runs: the one `--interface` names, or the only one
/// with tests.
fn debugged<'a>(root: &Path, interfaces: &'a [InterfaceDir], only: Option<&str>) -> Result<&'a InterfaceDir> {
    let tested: Vec<&InterfaceDir> = interfaces.iter().filter(|i| !files_under(&i.dir, &is_test).is_empty()).collect();
    let names = || tested.iter().map(|i| i.label()).collect::<Vec<_>>().join(", ");
    match only {
        Some(chosen) => match tested.iter().find(|i| names_interface(root, chosen, i)) {
            Some(found) => Ok(found),
            None => bail!("`--interface {chosen}` isn't an interface with tests (those with tests: {})", names()),
        },
        None if tested.len() == 1 => Ok(tested[0]),
        None if tested.is_empty() => bail!("no interface has tests (`*.test.ts` in its folder) to debug"),
        None => bail!(
            "a debugger attaches to one interface's tests at a time: add `--interface <name>` (those with tests: {})",
            names()
        ),
    }
}

/// One interface's tests, as `test` gathers them before running them.
struct Suite {
    label: String,
    /// Its `*.test.ts` files; none: "no tests".
    tests: Vec<PathBuf>,
    /// Its fixtures as JSON (name → text), and its formats (`format_spec`).
    fixtures: String,
    formats: String,
}

/// What the SDK's runner is asked (the options of `__runTests` in testing.ts).
#[derive(serde::Serialize, Clone, Copy)]
struct Runner<'a> {
    filter: Option<&'a str>,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    names: &'a [String],
    list: bool,
    places: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    index: Option<usize>,
    /// Each test's time limit (`--timeout`): set on the isolate, not sent to the runner.
    #[serde(skip)]
    timeout: std::time::Duration,
}

impl Runner<'_> {
    fn options(self) -> String {
        serde_json::to_string(&self).expect("the runner's options are JSON")
    }
}

/// Why the tests after a runaway didn't run under a debugger.
const NOT_RUN_DEBUGGED: &str =
    "a test before it ran away, and the debugger's session belonged to its runtime: run them again";

/// One interface's tests, as they went.
#[derive(Default)]
struct Ran {
    /// What the test files (and the code they import) wrote to `console` while loading.
    loading: String,
    /// Each test's report in order (with `--list`, each test listed).
    results: Vec<TestReport>,
    /// The test files didn't load (or didn't load again after a runaway): the error, and what
    /// they wrote to `console` until then.
    failed: Option<(String, String)>,
}

/// What `run_suite` tells as it happens: with `--json`, each becomes a line at once.
enum Told<'a> {
    Loaded(&'a str),
    Test(&'a TestReport),
    Failed { error: &'a str, output: &'a str },
}

impl Ran {
    fn test(&mut self, report: TestReport, told: &mut dyn FnMut(Told<'_>)) {
        told(Told::Test(&report));
        self.results.push(report);
    }

    fn fail(&mut self, error: String, output: String, told: &mut dyn FnMut(Told<'_>)) {
        told(Told::Failed { error: &error, output: &output });
        self.failed = Some((error, output));
    }
}

/// The tests `runner` chooses, listed (only the one at `index` when given).
async fn listed(isolate: &mut Isolate, runner: Runner<'_>, index: Option<usize>) -> Result<Vec<TestReport>> {
    let options = Runner { list: true, index, ..runner }.options();
    Ok(serde_json::from_str(&isolate.run_tests_with(&options).await?)?)
}

/// One interface's tests, loaded and run one test a call, each told as it ends. Under a debugger
/// (`debugged`: where it listens, the interface) the isolate is offered to one and waits for it
/// before any code loads.
///
/// A test that runs away (past its time limit, or the heap) is that test's failure: V8 drops all
/// the isolate's pending work with it, so the runner's own call goes too, and the code the test
/// ran may have left module state half-changed. The tests after it run in a fresh isolate (the
/// files loaded again); under a debugger they're reported not run, as its session is the old one's.
async fn run_suite(
    paths: &[&Path],
    fixtures: &str,
    formats: &str,
    runner: Runner<'_>,
    debugged: Option<(std::net::SocketAddr, &str)>,
    told: &mut dyn FnMut(Told<'_>),
) -> Ran {
    let mut server = None; // the debugger's, serving until these tests are done
    let mut before_loading = |isolate: &mut Isolate| -> Result<()> {
        if let Some((addr, label)) = debugged {
            server = Some(wait_for_debugger(isolate, addr, label, paths[0])?);
        }
        Ok(())
    };
    let hook: Option<ductus_script::BeforeLoading> = if debugged.is_some() { Some(&mut before_loading) } else { None };
    let ran = match Isolate::tests_inspected(paths, fixtures, formats, hook).await {
        Ok(isolate) => run_loaded(isolate, paths, fixtures, formats, runner, debugged.is_some(), told).await,
        Err(failed) => {
            let mut ran = Ran::default();
            ran.fail(format!("{:#}", failed.error), failed.output, told);
            ran
        }
    };
    drop(server); // the debugger's session ends with the run
    ran
}

/// `run_suite` once the test files loaded into `isolate`.
async fn run_loaded(
    mut isolate: Isolate,
    paths: &[&Path],
    fixtures: &str,
    formats: &str,
    runner: Runner<'_>,
    debugged: bool,
    told: &mut dyn FnMut(Told<'_>),
) -> Ran {
    let mut ran = Ran { loading: isolate.take_console(), ..Default::default() };
    isolate.set_tests_timeout(runner.timeout);
    if !ran.loading.is_empty() {
        told(Told::Loaded(&ran.loading));
    }
    if runner.list {
        match listed(&mut isolate, runner, None).await {
            Ok(tests) => tests.into_iter().for_each(|t| ran.test(t, told)),
            Err(e) => ran.fail(format!("{e:#}"), isolate.take_console(), told),
        }
        return ran;
    }
    let mut index = 0;
    loop {
        let started = std::time::Instant::now();
        let runaway = match isolate.run_tests_with(&Runner { index: Some(index), ..runner }.options()).await {
            Ok(report) => match serde_json::from_str::<Vec<TestReport>>(&report) {
                Ok(reports) if reports.is_empty() => break, // past the last
                Ok(reports) => {
                    reports.into_iter().for_each(|r| ran.test(r, told));
                    index += 1;
                    continue;
                }
                Err(e) => {
                    ran.fail(format!("the test runner's report: {e}"), String::new(), told);
                    break;
                }
            },
            Err(e) => match e.downcast_ref::<Runaway>() {
                Some(runaway) => *runaway,
                None => {
                    ran.fail(format!("{e:#}"), isolate.take_console(), told);
                    break;
                }
            },
        };
        let ms = started.elapsed().as_millis() as u64;
        let output = isolate.take_console();
        let stopped = |listed: Option<TestReport>| TestReport {
            ok: Some(false),
            error: Some(runaway.to_string()),
            ms: Some(ms),
            output: (!output.is_empty()).then(|| output.clone()),
            // Its name and place come from listing it; should that fail, its number says which.
            ..listed.unwrap_or_else(|| TestReport {
                name: format!("test {} of this interface", index + 1),
                ..Default::default()
            })
        };
        if debugged {
            let mut rest = listed(&mut isolate, runner, None).await.unwrap_or_default().into_iter().skip(index);
            ran.test(stopped(rest.next()), told);
            for test in rest {
                ran.test(TestReport { not_run: Some(NOT_RUN_DEBUGGED.into()), ..test }, told);
            }
            break;
        }
        // The old isolate goes first: a thread's isolates must be dropped in the reverse order
        // they were made (dev-guide/script-runtime.md).
        drop(isolate);
        isolate = match Isolate::tests(paths, fixtures, formats).await {
            Ok(mut fresh) => {
                fresh.take_console(); // what loading writes was shown the first time
                fresh.set_tests_timeout(runner.timeout);
                let this = listed(&mut fresh, runner, Some(index)).await.ok().and_then(|mut l| l.pop());
                ran.test(stopped(this), told);
                fresh
            }
            Err(failed) => {
                ran.test(stopped(None), told);
                let error = format!("loading the tests again after a runaway: {:#}", failed.error);
                ran.fail(error, failed.output, told);
                break;
            }
        };
        index += 1;
    }
    ran
}

/// Offer `isolate` to debuggers on `addr` and wait for one, saying so on stderr (stdout may be
/// `--json`). The server is returned: it serves until dropped.
fn wait_for_debugger(
    isolate: &mut Isolate,
    addr: std::net::SocketAddr,
    label: &str,
    first_test: &Path,
) -> Result<ductus_runtime::inspect::Inspector> {
    use ductus_runtime::inspect::{Attach, Inspector, Target};
    let inspector = Inspector::listen(addr)?;
    let say: std::sync::Arc<dyn Fn(Attach) + Send + Sync> = std::sync::Arc::new(|what| match what {
        Attach::Attached => eprintln!("debugger attached: no time limit on the tests while it is"),
        Attach::Detached => eprintln!("debugger detached: the time limit applies again"),
    });
    let id = inspector.add(Target {
        title: format!("{label} tests"),
        url: ductus_script::module_url(first_test)?,
        sessions: isolate.inspector_sessions().context("the isolate has no inspector")?,
        switch: isolate.debug_switch(),
        say,
    });
    eprintln!(
        "{label}: waiting for a debugger on {addr} (ws://{addr}/{id}): VS Code's \"Ductus: debug these tests\", or chrome://inspect in Chrome"
    );
    isolate.wait_for_debugger();
    Ok(inspector)
}

/// A test's report from the SDK's runner (`TestResult` in testing.ts), or made here for a test
/// that ran away or didn't run.
#[derive(serde::Deserialize, Default)]
struct TestReport {
    /// Why it didn't run (set here, never by the runner).
    #[serde(skip)]
    not_run: Option<String>,
    name: String,
    ok: Option<bool>,
    error: Option<String>,
    ms: Option<u64>,
    at: Option<Where>,
    #[serde(rename = "failedAt")]
    failed_at: Option<Where>,
    expected: Option<String>,
    actual: Option<String>,
    output: Option<String>,
}

/// A test's `console` lines under it, marked as its own (`│`) so they read apart from ours.
fn output_lines(output: &str) -> String {
    output.lines().map(|l| format!("      │ {l}")).collect::<Vec<_>>().join("\n")
}

#[derive(serde::Deserialize)]
struct Where {
    url: String,
    line: u32,
    column: u32,
}

impl Where {
    fn json(&self, root: &Root) -> serde_json::Value {
        serde_json::json!({ "file": root.relative(&self.url), "line": self.line, "column": self.column })
    }

    fn text(&self, root: &Root) -> String {
        format!("{}:{}:{}", root.relative(&self.url), self.line, self.column)
    }
}

/// Run each interface's `*.test.ts` files (or list them). Returns false if anything failed, or
/// a filter matched nothing.
pub async fn test(root: &Path, env: &str, options: TestOptions<'_>) -> Result<bool> {
    let TestOptions { interface: only, filter, names, list, json, read_only, inspect, timeout } = options;
    if !read_only {
        write_types(root).await?;
    }
    let env = Environment::load(root, env)?;
    let interfaces = interface_dirs(root, &env)?;
    let debugged = match inspect {
        Some(_) => Some(debugged(root, &interfaces, only.first().map(String::as_str))?.label()),
        None => None,
    };
    // Every name given must be an interface: a typo would otherwise run nothing and pass.
    if let Some(unknown) = only.iter().find(|o| !interfaces.iter().any(|i| names_interface(root, o, i))) {
        let names: Vec<String> = interfaces.iter().map(|i| i.label()).collect();
        bail!("`--interface {unknown}` isn't an interface of this project (they are: {})", names.join(", "));
    }
    let project = &Root::new(root);
    let (mut passed, mut failed, mut found, mut not_run) = (0, 0, 0, 0);
    let mut loads_failed = false;
    let mut seen = BTreeSet::new(); // the names that ran (or were listed), for `--test`
    let started = std::time::Instant::now();
    let say = |line: String| {
        if !json {
            println!("{line}");
        }
    };
    let emit = |value: serde_json::Value| {
        if json {
            println!("{value}");
        }
    };
    // Every test's place only where it's shown (writing a stack costs ~30 µs a test).
    let runner = Runner { filter, names, list, places: json, index: None, timeout };

    // Each interface's suite on this thread first (what to run, its fixtures read), in order.
    let mut suites = Vec::new();
    for iface in &interfaces {
        let label = iface.label();
        if debugged.as_ref().is_some_and(|d| *d != label)
            || (!only.is_empty() && !only.iter().any(|o| names_interface(root, o, iface)))
        {
            continue;
        }
        let tests = files_under(&iface.dir, &is_test);
        if tests.is_empty() {
            suites.push(Suite { label, tests, fixtures: String::new(), formats: String::new() });
            continue;
        }
        let fixtures_dir = iface.dir.join("fixtures");
        let mut fixtures = BTreeMap::new();
        for f in files_under(&fixtures_dir, &|_| true) {
            let name = f.strip_prefix(&fixtures_dir).unwrap().to_string_lossy().replace('\\', "/");
            fixtures.insert(name, std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?);
        }
        let formats = iface
            .config
            .as_ref()
            .map(|c| c.format_spec())
            .unwrap_or_else(|_| ductus_script::DEFAULT_FORMATS.to_string());
        suites.push(Suite { label, tests, fixtures: serde_json::to_string(&fixtures)?, formats });
    }

    // Then run, spread over threads (each suite in an isolate of its own, as before). With
    // `--json` each line is written the moment it's known, from the suite's thread (an editor
    // shows a test's result as it ends; each line names its interface); the text waits for the
    // interface's turn below, so it reads as one thread wrote it. Under a debugger there's one
    // suite: its thread is the one the inspector's tasks need (a single-threaded runtime of its
    // own, as the engine's workers have).
    let run = |runtime: &tokio::runtime::Runtime, _: &mut (), suite: &Suite| {
        if suite.tests.is_empty() {
            return None;
        }
        let paths: Vec<&Path> = suite.tests.iter().map(PathBuf::as_path).collect();
        let debugged = inspect.map(|addr| (addr, suite.label.as_str()));
        let mut told = |what: Told<'_>| {
            if json {
                println!("{}", told_line(&suite.label, what, project));
            }
        };
        Some(runtime.block_on(run_suite(&paths, &suite.fixtures, &suite.formats, runner, debugged, &mut told)))
    };
    crate::spread::in_order(&suites, crate::spread::threads(), run, |i, ran| {
        let label = &suites[i].label;
        let Some(Ran { loading, results, failed: load_failed }) = ran else {
            if filter.is_none() && names.is_empty() {
                say(format!("{label}: no tests"));
            }
            return Ok(());
        };
        if results.is_empty() && loading.is_empty() && load_failed.is_none() {
            return Ok(()); // nothing matched the filter here
        }
        say(label.clone());
        if !loading.is_empty() {
            say(format!("  while loading\n{}", output_lines(&loading)));
        }
        for r in &results {
            found += 1;
            seen.insert(r.name.clone());
            match (&r.not_run, r.ok) {
                (Some(_), _) => not_run += 1,
                (None, Some(true)) => passed += 1,
                (None, Some(false)) => failed += 1,
                (None, None) => {}
            }
            say(test_text(r, project));
        }
        if let Some((error, output)) = load_failed {
            failed += 1;
            loads_failed = true;
            let mut text = "  ✗ failed to load tests\n".to_string();
            if !output.is_empty() {
                text.push_str(&format!("{}\n", output_lines(&output)));
            }
            text.push_str(&indent(&project.readable(&error), 6));
            say(text);
        }
        Ok(())
    })?;

    let unmatched = filter.filter(|_| found == 0 && failed == 0);
    if let Some(text) = unmatched {
        say(format!("no test's name contains `{text}`"));
    }
    // Every name given must be a test's: a typo would otherwise run nothing of it and pass.
    let unnamed: Vec<&String> =
        if loads_failed { Vec::new() } else { names.iter().filter(|n| !seen.contains(*n)).collect() };
    for name in &unnamed {
        say(format!("no test is named `{name}`"));
    }
    if list {
        say(format!("\n{found} test(s)"));
        emit(serde_json::json!({ "type": "summary", "tests": found }));
    } else {
        let also = if not_run > 0 { format!(", {not_run} not run") } else { String::new() };
        say(format!("\n{passed} passed, {failed} failed{also}"));
        let ms = started.elapsed().as_millis() as u64;
        let mut summary = serde_json::json!({ "type": "summary", "passed": passed, "failed": failed, "ms": ms });
        if not_run > 0 {
            summary["notRun"] = not_run.into();
        }
        emit(summary);
    }
    Ok(failed == 0 && unmatched.is_none() && unnamed.is_empty())
}

/// A `--json` line for what `run_suite` told about `interface`'s tests.
fn told_line(interface: &str, what: Told<'_>, project: &Root) -> serde_json::Value {
    match what {
        Told::Loaded(output) => serde_json::json!({ "type": "output", "interface": interface, "output": output }),
        Told::Test(r) => test_json(interface, r, project),
        Told::Failed { error, output } => {
            let error = project.readable(error);
            let mut line = serde_json::json!({ "type": "load", "interface": interface, "error": error });
            if !output.is_empty() {
                line["output"] = output.into();
            }
            line
        }
    }
}

/// A test's `--json` line.
fn test_json(interface: &str, r: &TestReport, project: &Root) -> serde_json::Value {
    let mut line = serde_json::json!({ "type": "test", "interface": interface, "name": r.name });
    if let Some(at) = &r.at {
        line["file"] = project.relative(&at.url).into();
        (line["line"], line["column"]) = (at.line.into(), at.column.into());
    }
    if let Some(o) = &r.output {
        line["output"] = o.as_str().into();
    }
    if let Some(why) = &r.not_run {
        line["notRun"] = why.as_str().into();
        return line;
    }
    if r.ok == Some(false) {
        line["error"] = project.readable(r.error.as_deref().unwrap_or("")).into();
        if let Some(w) = &r.failed_at {
            line["failure"] = w.json(project);
        }
        if let (Some(expected), Some(actual)) = (&r.expected, &r.actual) {
            line["expected"] = expected.as_str().into();
            line["actual"] = actual.as_str().into();
        }
    }
    if let Some(ok) = r.ok {
        line["ok"] = ok.into();
        line["ms"] = r.ms.unwrap_or(0).into();
    }
    line
}

/// A test as the text output shows it.
fn test_text(r: &TestReport, project: &Root) -> String {
    let place = r.at.as_ref().map(|w| w.text(project)).unwrap_or_default();
    // Its output first: it was written before the failure (if any) below.
    let output = r.output.as_deref().map(|o| format!("\n{}", output_lines(o))).unwrap_or_default();
    if let Some(why) = &r.not_run {
        return format!("  - {}  ({place})  not run: {why}", r.name);
    }
    match r.ok {
        None => format!("  {}  ({place})", r.name),
        Some(true) => format!("  ✓ {} ({}ms){output}", r.name, r.ms.unwrap_or(0)),
        Some(false) => {
            // A thrown error's stack says where (readable); a failed `expect` has none.
            let error = project.readable(r.error.as_deref().unwrap_or(""));
            let mut shown = error.clone();
            if let Some(w) = &r.failed_at
                && !error.lines().any(|l| l.trim_start().starts_with("at "))
            {
                shown.push_str(&format!("\nat {}", w.text(project)));
            }
            format!("  ✗ {}  ({place}){output}\n{}", r.name, indent(&shown, 6))
        }
    }
}

/// Project files by interface name (`interfaces/adt/interface.yaml`), with each one's config, to
/// place findings about an interface.
struct Places<'a> {
    files: BTreeMap<String, (String, Option<&'a InterfaceConfig>)>,
}

impl<'a> Places<'a> {
    fn new(root: &Path, interfaces: &'a [InterfaceDir]) -> Self {
        let files = interfaces
            .iter()
            .map(|i| (i.label(), (relative_path(root, &i.dir.join("interface.yaml")), i.config.as_ref().ok())))
            .collect();
        Self { files }
    }

    fn file(&self, interface: &str) -> Option<&str> {
        self.files.get(interface).map(|(f, _)| f.as_str())
    }

    /// A check's finding placed in the interface.yaml and at the key it names.
    fn problem(&self, report: &Report, finding: Finding, problem: &ductus_core::yaml::Problem) -> Finding {
        match problem.interface.as_deref().and_then(|i| self.file(i).map(|f| (i, f))) {
            Some((interface, file)) => report.at_key(finding.interface(interface), file, &problem.key),
            None => finding,
        }
    }

    /// Where a TLS check's place (`interface `adt` destination `lab``, `database `x`
    /// (resources.yaml)`, `alerts.smtp`) is written: the file and key.
    fn tls(&self, text: &str) -> Option<(String, Vec<String>, Option<String>)> {
        let quoted = |s: &str| s.split('`').nth(1).map(str::to_string);
        if let Some(rest) = text.strip_prefix("interface `") {
            let name = rest.split('`').next()?;
            let (file, config) = self.files.get(name)?;
            let key = match rest.split_once("destination `").and_then(|(_, d)| d.split('`').next()) {
                Some(d) => {
                    config.map(|c| c.destination_key(d)).unwrap_or_default().into_iter().map(String::from).collect()
                }
                None => vec!["source".to_string()],
            };
            return Some((file.clone(), key, Some(name.to_string())));
        }
        if text.starts_with("api (ductus.yaml)") {
            return Some(("ductus.yaml".into(), vec!["api".into(), "tls".into()], None));
        }
        for section in ["alerts", "telemetry"] {
            if let Some(rest) = text.strip_prefix(section).and_then(|r| r.strip_prefix('.')) {
                let path = rest.split(':').next()?;
                let key = std::iter::once(section).chain(path.split('.')).map(String::from).collect();
                return Some(("ductus.yaml".into(), key, None));
            }
        }
        let (prefix, _) = text.split_once(" (resources.yaml)")?;
        let section = match prefix.split(' ').next()? {
            "api" => "apis",
            "ldap" => "ldap",
            "database" => "databases",
            _ => return None,
        };
        Some(("resources.yaml".into(), vec![section.to_string(), quoted(prefix)?], None))
    }
}

/// A path under the project, relative to it, with `/`.
fn relative_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// `tls:` on the listeners, `ca` and `certificate` on what the engine connects to, and the
/// `certificates:` entries: names, kinds, files, keys, expiry, and the API on the network without
/// TLS.
fn check_tls<'a>(
    report: &mut Report,
    places: &Places,
    root: &Path,
    env: &Environment,
    resources: &ductus_core::Resources,
    configs: impl IntoIterator<Item = &'a InterfaceConfig> + Clone,
) {
    let settings = ductus_core::settings::Settings::load(root).ok();
    let api = settings.as_ref().map(|s| &s.api);
    // Broken alert settings are reported below; their TLS names are checked once they load.
    let alerts = settings.as_ref().and_then(|s| s.alerts(env).ok().flatten());
    let otlp = settings.as_ref().and_then(|s| s.telemetry(env).ok()).and_then(|t| t.otlp);
    let mut wrong = ductus_core::tls::check(
        &ductus_core::tls::listeners(configs.clone(), api.and_then(|a| a.tls.as_ref())),
        resources,
    );
    wrong.extend(ductus_core::tls::check_outbound(
        &ductus_core::tls::outbound(configs, resources, alerts.as_ref(), otlp.as_ref()),
        resources,
    ));
    for problem in wrong {
        let finding = Finding::error("DUC210", &problem);
        let finding = match places.tls(&problem) {
            Some((file, key, interface)) => {
                let finding = report.at_key(finding, &file, &key);
                if let Some(i) = interface { finding.interface(&i) } else { finding }
            }
            None => finding,
        };
        report.add(finding);
    }
    for (name, entry) in &resources.certificates {
        let key = ["certificates", name.as_str()];
        // One at a time, so every broken one is reported.
        match ductus_runtime::tls::Certificates::load(&BTreeMap::from([(name.clone(), entry.clone())])) {
            Err(e) => {
                let finding = report.at_key(Finding::error("DUC211", format!("{e:#}")), "resources.yaml", &key);
                report.add(finding);
            }
            Ok(loaded) => match loaded.pairs().next().map(|p| p.about()) {
                None => report.ok(format!("certificate `{name}`: a CA")),
                Some(about) => {
                    let days = (about.not_after - chrono::Utc::now()).num_days();
                    let line = format!(
                        "certificate `{name}`: {} ({}), expires {} ({days} days)",
                        about.subject,
                        about.names.join(", "),
                        about.not_after.format("%Y-%m-%d")
                    );
                    if days < 30 {
                        let finding = Finding::warning("DUC212", format!("{line}: renew it soon")).hint("renew it");
                        let finding = report.at_key(finding, "resources.yaml", &key);
                        report.add(finding);
                    } else {
                        report.ok(line)
                    }
                }
            },
        }
    }
    for (name, entry) in &resources.pgp {
        let key = ["pgp", name.as_str()];
        // One at a time, so every broken one is reported.
        match ductus_runtime::pgp::Key::load(name, entry) {
            Err(e) => {
                let finding = Finding::error("DUC215", format!("pgp key `{name}`: {e:#}"));
                report.add(report.at_key(finding, "resources.yaml", &key));
            }
            Ok(loaded) => {
                let about = loaded.about();
                let kind = if about.secret { "our secret key" } else { "a partner's public key" };
                let line = format!("pgp key `{name}`: {kind}, {} ({})", about.user_id, about.fingerprint);
                match about.not_after {
                    None => report.ok(format!("{line}, never expires")),
                    Some(at) => {
                        let days = (at - chrono::Utc::now()).num_days();
                        let ends = about.earliest.as_deref().map(|p| format!(" ({p})")).unwrap_or_default();
                        let line = format!("{line}, expires {}{ends} ({days} days)", at.format("%Y-%m-%d"));
                        if days < 30 {
                            let finding = Finding::warning("DUC216", format!("{line}: replace it soon"))
                                .hint("extend it or get a new key");
                            report.add(report.at_key(finding, "resources.yaml", &key));
                        } else {
                            report.ok(line)
                        }
                    }
                }
            }
        }
    }
    if let Some(api) = api
        && api.tls.is_none()
        && let Ok(Some((host, _))) = api.address(None)
        && !ductus_core::settings::loopback(&host)
    {
        let finding = Finding::warning(
            "DUC213",
            format!(
                "api.listen `{}` is on the network without TLS: passwords and tokens cross it readable, and browsers won't keep the session cookie; add `tls: {{ certificate: <name> }}` to `api`",
                api.listen
            ),
        )
        .hint("add `tls: { certificate: <name> }` to `api`");
        let finding = report.at_key(finding, "ductus.yaml", &["api", "listen"]);
        report.add(finding);
    }
}

/// What `validate` warns about directory sign-in: settings under which a renamed person and a
/// new person given a departed one's name can't be told apart.
fn directory_warnings(auth: &ductus_core::ldap::LdapAuth) -> Vec<String> {
    let mut out = Vec::new();
    if auth.attributes.id_source() == ductus_core::ldap::IdSource::None {
        out.push(
            "auth.ldap.attributes.id is `none`: accounts are known by sign-in name only, so a person renamed in the directory gets a second account and someone given a departed person's name gets theirs (tokens included, if not revoked); leave it out (objectGUID or entryUUID) or name the attribute that has an id".to_string(),
        );
    }
    if auth.attributes.username.is_none() && auth.username_attribute().is_none() {
        out.push(format!(
            "auth.ldap.user_filter `{}` doesn't match {{username}} against one attribute: a refresh can't see a sign-in name change; set attributes.username",
            auth.user_filter
        ));
    }
    out
}

/// What `validate` says about `allow:` lists: a summary, names that don't resolve from here,
/// senders `about.from.hosts` names that the list would refuse, and an API list that leaves
/// out this machine. Warnings only: DNS seen from here may not be the engine's.
async fn check_allow<'a>(
    report: &mut Report,
    places: &Places<'_>,
    configs: impl Iterator<Item = &'a InterfaceConfig>,
    api: Option<&ductus_core::allow::Allow>,
) {
    const API: &str = "api (ductus.yaml)";
    let lists: Vec<(String, &ductus_core::allow::Allow, &[String])> = configs
        .filter_map(|c| c.source.allow().map(|a| (c.name.clone(), a, c.about.from.hosts.as_slice())))
        .chain(api.map(|a| (API.to_string(), a, &[][..])))
        .collect();
    if lists.is_empty() {
        return;
    }
    // Every name once (lists, and the hosts `about` names).
    let mut names: Vec<String> = lists
        .iter()
        .flat_map(|(_, a, hosts)| {
            let listed = a.rules().map(|r| r.names).unwrap_or_default();
            let about = hosts.iter().filter(|h| matches!(ductus_core::about::Network::parse(h), Ok(None)));
            listed.into_iter().chain(about.map(|h| h.trim().to_ascii_lowercase()))
        })
        .collect();
    names.sort();
    names.dedup();
    let mut found: BTreeMap<String, Vec<std::net::IpAddr>> = BTreeMap::new();
    for name in names {
        let lookup =
            tokio::time::timeout(std::time::Duration::from_secs(5), tokio::net::lookup_host((name.as_str(), 0)));
        let ips = match lookup.await {
            Ok(Ok(a)) => a.map(|a| ductus_core::allow::canonical(a.ip())).collect(),
            _ => Vec::new(),
        };
        found.insert(name, ips);
    }
    let resolve = |name: &str| found.get(name).cloned().unwrap_or_default();

    report.ok(format!(
        "who may connect: {} listener(s) with an `allow:` list ({})",
        lists.len(),
        lists.iter().map(|(n, ..)| n.as_str()).collect::<Vec<_>>().join(", ")
    ));
    for (name, allow, hosts) in &lists {
        let Ok(rules) = allow.rules() else { continue };
        // The list's place: the interface's source, or the API's in ductus.yaml.
        let place = |report: &Report, finding: Finding, key: &[&str]| match places.file(name) {
            Some(file) => report.at_key(finding.interface(name), file, key),
            None => report.at_key(finding, "ductus.yaml", &["api", "allow"]),
        };
        for listed in &rules.names {
            if resolve(listed).is_empty() {
                let finding = Finding::warning(
                    "DUC220",
                    format!(
                        "{name}: `allow` names `{listed}`, which doesn't resolve from here: nothing is let in for it until it does (the engine looks again every 5 minutes)"
                    ),
                );
                let finding = place(report, finding, &["source"]);
                report.add(finding);
            }
        }
        for host in hosts.iter() {
            let finding = match rules.covers(host, &resolve) {
                Some(true) => continue,
                Some(false) => Finding::warning(
                    "DUC221",
                    format!(
                        "{name}: about.from.hosts `{host}` isn't covered by `allow`: connections from it will be refused"
                    ),
                ),
                None => Finding::warning(
                    "DUC222",
                    format!(
                        "{name}: can't tell whether about.from.hosts `{host}` is allowed (it doesn't resolve from here)"
                    ),
                ),
            };
            let finding = place(report, finding, &["about", "from", "hosts"]);
            report.add(finding);
        }
        let local = [std::net::IpAddr::from([127, 0, 0, 1]), std::net::Ipv6Addr::LOCALHOST.into()];
        let here = |ip| rules.permits(ip, |n, ip| resolve(n).contains(&ip));
        if name == API && !local.into_iter().any(here) {
            let finding = Finding::warning(
                "DUC223",
                "api.allow leaves out 127.0.0.1: `ductus status`, `drain` and the web UI on this machine will be refused (add 127.0.0.1 if you use them here)",
            )
            .hint("add 127.0.0.1 to api.allow if you use them here");
            let finding = report.at_key(finding, "ductus.yaml", &["api", "allow"]);
            report.add(finding);
        }
    }
}

/// Check configs, module loading and types. Returns false if anything is wrong. `json`: one JSON
/// document with every finding (and the functions interfaces use) instead of the text.
pub async fn validate(
    root: &Path,
    env: &str,
    database_url: Option<String>,
    read_only: bool,
    json: bool,
) -> Result<bool> {
    let mut report = Report::new(root, json);
    check_project(&mut report, root, env, database_url, read_only).await?;
    report.finish(env)
}

/// Everything `validate` checks, into `report`.
async fn check_project(
    report: &mut Report,
    root: &Path,
    env: &str,
    database_url: Option<String>,
    read_only: bool,
) -> Result<()> {
    let types = if read_only { Isolate::generate_types().await? } else { write_types(root).await? };

    report.say(format!("environment: {env}"));
    let env = match Environment::load(root, env) {
        Ok(e) => e,
        Err(e) => {
            let file = format!("environments/{env}.yaml");
            let finding = report.load_error(100, Severity::Error, format!("{e:#}"), &e, &file);
            report.add(finding);
            return Ok(());
        }
    };
    const RESOURCES: &str = "resources.yaml";
    let resources = match ductus_core::Resources::load(root, &env) {
        Ok(r) => {
            if !r.databases.is_empty()
                || !r.sftp.is_empty()
                || !r.apis.is_empty()
                || !r.ldap.is_empty()
                || !r.certificates.is_empty()
            {
                let directories =
                    if r.ldap.is_empty() { String::new() } else { format!(", {} directory(ies)", r.ldap.len()) };
                let certificates = if r.certificates.is_empty() {
                    String::new()
                } else {
                    format!(", {} certificate(s)", r.certificates.len())
                };
                report.ok(format!(
                    "resources: {} database(s), {} SFTP server(s), {} API(s){directories}{certificates}",
                    r.databases.len(),
                    r.sftp.len(),
                    r.apis.len()
                ));
            }
            for (name, written, read) in &r.without_drive {
                let finding = Finding::warning(
                    "DUC115",
                    format!(
                        "certificate `{name}`: `{}` has no drive letter, so Windows reads it from the project's drive: {}. Write the whole path (C:\\... or \\\\server\\share\\...), or one relative to the project folder",
                        written.display(),
                        read.display()
                    ),
                )
                .hint("write the whole path (C:\\... or \\\\server\\share\\...), or one relative to the project folder");
                report.add(report.at_key(finding, RESOURCES, &["certificates", name.as_str()]));
            }
            for name in r.insecure_ldap() {
                let finding = Finding::warning(
                    "DUC116",
                    format!(
                        "ldap `{name}`: plain ldap:// (`plaintext: true`) sends passwords readable; use ldaps:// or `starttls: true` outside a test directory"
                    ),
                )
                .hint("use ldaps:// or `starttls: true` outside a test directory");
                report.add(report.at_key(finding, RESOURCES, &["ldap", name]));
            }
            for (name, mode) in r.unverified_postgres() {
                let finding = Finding::warning(
                    "DUC117",
                    format!(
                        "database `{name}`: `tls: {mode}` doesn't check its certificate (whoever answers at its address is believed, and sees every query): set `tls: verify-full`, with `ca:` for a private CA"
                    ),
                )
                .hint("set `tls: verify-full`, with `ca:` for a private CA");
                report.add(report.at_key(finding, RESOURCES, &["databases", name]));
            }
            for name in r.unverified_sqlserver() {
                let finding = Finding::warning(
                    "DUC118",
                    format!(
                        "database `{name}`: `trust_server_certificate: true` doesn't check its certificate (whoever answers at its address is believed, and sees every query): remove it, with `ca:` for a private CA (SQL Server's own generated certificate can't be verified: ask the DBA for one from your CA)"
                    ),
                )
                .hint("remove `trust_server_certificate`, with `ca:` for a private CA");
                report.add(report.at_key(finding, RESOURCES, &["databases", name]));
            }
            for name in r.ntlm_sqlserver() {
                let finding = Finding::warning(
                    "DUC119",
                    format!(
                        "database `{name}`: nothing says where the Windows account's domain is, so from Linux it logs in with NTLM, never Kerberos: Microsoft is retiring NTLM and some domains block it (the login is then refused)"
                    ),
                )
                .hint("give `host` as the server's full name (`sql1.hospital.org`), or name the domain controllers in `kdc`");
                report.add(report.at_key(finding, RESOURCES, &["databases", name]));
            }
            for note in crate::service::notes(Some(&r), false) {
                match note.strip_prefix("⚠ ") {
                    Some(warning) => report.add(Finding::warning("DUC150", warning)),
                    None => report.say(note),
                }
            }
            Some(r)
        }
        Err(e) => {
            let finding = report.load_error(110, Severity::Error, format!("resources: {e:#}"), &e, RESOURCES);
            report.add(finding);
            None
        }
    };

    let interfaces = interface_dirs(root, &env)?;
    let places = Places::new(root, &interfaces);
    // The analysis (what code names, imports and exports, the lints) and TypeScript's `tsc` (a
    // process: ~0.2 s at a thousand interfaces) side by side, on threads of their own while the
    // code loads on others.
    let type_check = {
        let (root, dirs) = (root.to_path_buf(), interfaces.iter().map(|i| i.dir.clone()).collect::<Vec<_>>());
        std::thread::spawn(move || -> Result<(ductus_script::Analysis, Types)> {
            let dirs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
            let mut files = BTreeMap::new();
            let shared = ductus_runtime::project::project_files(&root, &dirs, &mut files)?;
            let keys: Vec<String> = files.keys().cloned().collect();
            let typings_key = key(&root.join(TYPES_FILE));
            let tsc = std::thread::spawn(move || Types::check(&keys, &types, &typings_key));
            let analysis = ductus_script::analyze_syntax(&files, &shared, true);
            let types = tsc.join().map_err(|_| anyhow::anyhow!("the type checker's thread panicked"))?;
            Ok((analysis, types))
        })
    };
    // Each interface's code loaded in an isolate of its own, spread over threads. Not shared as a
    // start shares them: then code that reads what another interface's code left in the global
    // scope would pass or fail depending on which thread loaded what first.
    let mut loaded: Vec<Option<Result<()>>> = Vec::with_capacity(interfaces.len());
    let load = |runtime: &tokio::runtime::Runtime, _: &mut (), iface: &InterfaceDir| {
        let config = iface.config.as_ref().ok().filter(|c| c.has_code())?;
        Some(runtime.block_on(load_functions(config)))
    };
    // On half the CPUs (about the cores), leaving room for the type checker and V8's own threads:
    // with every CPU loading, the type check took 6–7 s instead of 2.4. At a thousand interfaces
    // (4 cores, 8 threads) 4 to 8 loaders measured alike within the noise, 2 slower.
    crate::spread::in_order(&interfaces, (crate::spread::threads() / 2).max(1), load, |_, result| {
        loaded.push(result);
        Ok(())
    })?;
    for (iface, loaded) in interfaces.iter().zip(loaded) {
        let label = iface.label();
        let file = places.file(&label).unwrap_or_default().to_string();
        match &iface.config {
            Err(e) => {
                let finding = report.load_error(120, Severity::Error, format!("{label}: {e:#}"), e, &file);
                report.add(finding.interface(&label));
                continue;
            }
            Ok(config) => {
                if let Some(Err(e)) = loaded {
                    let text = format!("{e:#}");
                    let finding = Finding::error("DUC125", format!("{label}: {}", first_line(&text))).interface(&label);
                    report.add(report.at_key(finding, &file, &function_key(config, &text)));
                    continue;
                }
                report.ok(format!("{label}: config and code load"));
            }
        }
    }

    // Keys that read nothing in any of the interface's own sample messages: a path that doesn't
    // match the sender's messages, caught before the engine is keyless with it.
    for iface in &interfaces {
        let Ok(config) = &iface.config else { continue };
        let label = iface.label();
        let file = places.file(&label).unwrap_or_default().to_string();
        for missed in keys_missed_in_fixtures(config, &iface.dir) {
            let finding = Finding::warning("DUC207", format!("{label}: {}", missed.text))
                .hint("open a fixture and find where the value is; write that path")
                .interface(&label);
            report.add(report.at_key(finding, &file, &missed.key));
        }
        // And a destination's `when:` that none of them passes: it would filter everything.
        for (destination, text) in whens_shut_in_fixtures(config, &iface.dir) {
            let finding = Finding::warning("DUC217", format!("{label}: {text}"))
                .hint("check the values against a fixture, or add a fixture of a message it should let through")
                .interface(&label);
            report.add(report.at_key(finding, &file, &["destinations", destination.as_str(), "when"]));
        }
        // An HTTP source's `schema`: it loads, and the fixtures match it.
        match ductus_runtime::callers::fixtures_against_schema(config) {
            Ok(rejected) => {
                for (fixture, why) in rejected {
                    let finding = Finding::warning(
                        "DUC218",
                        format!("{label}: fixtures/{fixture} doesn't match `schema`: {why}"),
                    )
                    .hint("fix the fixture, or loosen the schema if senders really send this")
                    .interface(&label);
                    report.add(report.at_key(finding, &file, &["source", "http", "schema"]));
                }
            }
            Err(e) => {
                let finding = Finding::error("DUC128", format!("{label}: {e:#}")).interface(&label);
                report.add(report.at_key(finding, &file, &["source", "http", "schema"]));
            }
        }
    }

    let configs = || interfaces.iter().filter_map(|i| i.config.as_ref().ok());
    let mut wiring: Vec<(&str, ductus_core::yaml::Problem)> =
        ductus_core::config::check_endpoints(configs()).into_iter().map(|p| ("DUC200", p)).collect();
    wiring.extend(ductus_core::config::check_routes(configs()).into_iter().map(|p| ("DUC201", p)));
    if let Some(r) = &resources {
        wiring.extend(r.missing_references(configs()).into_iter().map(|p| ("DUC202", p)));
        wiring.extend(ductus_core::pgp::check(configs(), r).into_iter().map(|p| ("DUC214", p)));
    }
    for (code, problem) in wiring {
        let finding = places.problem(report, Finding::error(code, &problem.text), &problem);
        report.add(finding);
    }
    for name in ductus_core::config::unrouted(configs()) {
        let finding = Finding::warning(
            "DUC204",
            format!(
                "{name}: has `source: internal` but no interface routes to it (`destinations: {{ {name}: {{ interface: {name} }} }}`)"
            ),
        )
        .hint(format!("route to it from another interface: `destinations: {{ {name}: {{ interface: {name} }} }}`"))
        .interface(name);
        let finding = match places.file(name) {
            Some(file) => report.at_key(finding, file, &["source"]),
            None => finding,
        };
        report.add(finding);
    }

    let (analysis, types) = type_check.join().map_err(|_| anyhow::anyhow!("the type checker's thread panicked"))??;
    if report.json() {
        add_uses(root, report, &places, configs(), &analysis);
    }

    // Databases and APIs named in code must exist (each place reported once, even in a shared
    // library many interfaces import).
    if let Some(r) = &resources {
        let mut seen = std::collections::BTreeSet::new();
        for config in configs() {
            for reference in code_references(config, &analysis) {
                if let Some(kind) = resource_kind(&reference.kind)
                    && let Some(missing) = r.missing(kind, &reference.name)
                    && seen.insert((&reference.file, reference.line, reference.column))
                {
                    let at = relative(root, &reference.file);
                    let finding = Finding::error(
                        "DUC203",
                        format!(
                            "{at}:{}:{} {}(\"{}\"): {missing}",
                            reference.line, reference.column, reference.kind, reference.name
                        ),
                    )
                    .file(at)
                    .at(reference.line, reference.column)
                    .interface(&config.name)
                    .hint(format!("add `{}` to resources.yaml, or use one it defines", reference.name));
                    report.add(finding);
                }
            }
        }
    }

    // Key functions that answer a promise or wait for something: at the engine their messages
    // would all be quarantined.
    for config in configs() {
        for (text, file, line, column) in key_function_problems(config, &analysis) {
            let at = relative(root, &file);
            let finding = Finding::error("DUC208", format!("{at}:{line}:{column} {text}"))
                .file(at)
                .at(line, column)
                .interface(&config.name)
                .hint("make it a plain function that reads the key from the message alone");
            report.add(finding);
        }
    }

    // `console` lines this environment writes to its log for every message: fine for a while, to
    // look into something, but not to keep (an environment saying `console: debug` is one where
    // logging everything is the point). Tests' own lines only show in `ductus test`.
    let lowest = env.console();
    if lowest != ductus_core::ConsoleLevel::Debug {
        let setting = format!("environments/{}.yaml", env.name);
        let level = match env.console_written() {
            true => format!("`console: {}`", lowest.as_str()),
            false => "`console:` isn't set, so `info`".to_string(),
        };
        // The functions the engine calls: their first argument is the message.
        let called: std::collections::BTreeSet<(String, String)> = configs()
            .flat_map(|c| c.functions().into_iter().flatten().chain(c.key_functions()))
            .map(|f| (key(&f.module), f.name))
            .collect();
        for call in analysis.console.iter().filter(|c| !c.file.ends_with(".test.ts")) {
            let whole = call.whole.as_ref().filter(|f| called.contains(&(call.file.clone(), f.to_string())));
            if let Some(function) = whole {
                let at = relative(root, &call.file);
                let text = format!(
                    "{at}:{}:{} console.{}() is given {function}()'s whole message: patient data in the engine's log; log an id and what was decided instead",
                    call.line, call.column, call.method
                );
                let finding = Finding::warning("DUC209", text)
                    .file(at)
                    .at(call.line, call.column)
                    .hint("log an id, like msg.get(\"MSH-10\"), not the message");
                report.add(finding);
                continue;
            }
            if !lowest.lets_through(ductus_core::ConsoleLevel::of_method(&call.method)) {
                continue;
            }
            let at = relative(root, &call.file);
            let how_often = if call.top_level { "at every start" } else { "for every message this code runs for" };
            let finding = Finding::warning(
                "DUC206",
                format!(
                    "{at}:{}:{} console.{}(): environment `{}` writes it to the log {how_often} ({level}); remove it once you've seen what you needed, or set `console: warn` (or `off`) in {setting}",
                    call.line, call.column, call.method, env.name
                ),
            )
            .file(at)
            .at(call.line, call.column)
            .hint(format!("remove it, or set `console: warn` (or `off`) in {setting}"));
            report.add(finding);
        }
    }

    // Which systems each interface connects, for `ductus impact`.
    let require_about = ductus_core::settings::Settings::load(root).map(|s| s.require_about).unwrap_or(false);
    let mut gaps = 0;
    for config in configs() {
        for gap in ductus_core::impact::about_gaps(config, resources.as_ref().unwrap_or(&Default::default())) {
            gaps += 1;
            let message = format!("{}: {gap}", config.name);
            let hint = gap.text.split_once(": ").map(|(_, fix)| fix.to_string()).unwrap_or_default();
            let finding =
                if require_about { Finding::error("DUC205", message) } else { Finding::warning("DUC205", message) };
            report.add(places.problem(report, finding.hint(hint), &gap));
        }
    }
    if !require_about && gaps > 0 {
        report.say(
            "  (warnings: `ductus impact` can't find what isn't named; `require_about: true` in ductus.yaml makes them errors)",
        );
    }

    // The company's own documentation fields (docs-schema.yaml) against their values.
    match ductus_core::docs::Schema::load(root) {
        Err(e) => {
            let finding = Finding::error("DUC250", format!("{}: {e:#}", ductus_core::docs::FILE));
            report.add(finding.file(ductus_core::docs::FILE));
        }
        Ok(schema) => {
            let none = Default::default();
            for line in ductus_core::docs::check_project(&schema, configs(), resources.as_ref().unwrap_or(&none)) {
                report.add(Finding::error("DUC251", line));
            }
        }
    }

    // Directory sign-in (`auth.ldap`): its directory must be in resources.yaml, with a usable `ca`.
    if let (Ok(settings), Some(r)) = (ductus_core::settings::Settings::load(root), &resources)
        && settings.auth.ldap.is_some()
    {
        // Its `ca` (a wrong name or kind, a CA that doesn't load) is reported with TLS below.
        let certificates = ductus_runtime::tls::Certificates::load_what_loads(&r.certificates);
        let ca_reported = settings
            .auth
            .ldap
            .as_ref()
            .and_then(|a| r.ldap.get(&a.resource))
            .is_some_and(|l| ductus_runtime::ldap::trust(l, &certificates).is_err());
        let ldap = ["auth", "ldap"];
        match ductus_runtime::ldap::Directory::new(settings.auth.ldap.as_ref(), r, &certificates) {
            Ok(Some(d)) => {
                report.ok(format!("sign-in with directory `{}` ({})", d.name, d.server.url));
                for line in directory_warnings(&d.auth) {
                    report.add(report.at_key(Finding::warning("DUC231", line), "ductus.yaml", &ldap));
                }
            }
            Ok(None) => {}
            Err(_) if ca_reported => {}
            Err(e) => report.add(report.at_key(Finding::error("DUC230", format!("{e:#}")), "ductus.yaml", &ldap)),
        }
    }

    // TLS: what each listener names, and each certificate loads as the engine would load it.
    if let Some(r) = &resources {
        check_tls(report, &places, root, &env, r, configs());
    }
    // Who may connect: warnings only (malformed lists are refused when the config loads).
    let api_allow = ductus_core::settings::Settings::load(root).ok().and_then(|s| s.api.allow);
    check_allow(report, &places, configs(), api_allow.as_ref()).await;

    // Alerts (`alerts:` in ductus.yaml), with this environment's variables and secrets.
    const SETTINGS: &str = "ductus.yaml";
    match ductus_core::settings::Settings::load(root) {
        Err(e) => {
            let finding = report.load_error(130, Severity::Error, format!("{e:#}"), &e, SETTINGS);
            report.add(finding);
        }
        Ok(settings) => match settings.alerts(&env) {
            Err(e) => {
                let finding = report.load_error(130, Severity::Error, format!("{e:#}"), &e, SETTINGS);
                report.add(finding);
            }
            Ok(None) => {
                for config in configs().filter(|c| !c.alert.to.is_empty()) {
                    let finding = Finding::warning(
                        "DUC240",
                        format!("{}: alert.to is set, but ductus.yaml has no `alerts:`", config.name),
                    )
                    .hint("add `alerts:` to ductus.yaml, or remove `alert.to`")
                    .interface(&config.name);
                    let file = places.file(&config.name).unwrap_or_default().to_string();
                    report.add(report.at_key(finding, &file, &["alert", "to"]));
                }
            }
            Ok(Some(alerts)) => {
                report.ok(format!("alerts: {} channel(s), {} rule(s)", alerts.channels.len(), alerts.rules.len()));
                for warning in alerts.warnings() {
                    report.add(report.at_key(Finding::warning("DUC241", warning), SETTINGS, &["alerts"]));
                }
                for problem in configs().flat_map(|c| alerts.check_interface(&c.name, &c.alert)) {
                    report.add(places.problem(report, Finding::error("DUC242", &problem.text), &problem));
                }
                // With the database, owners are matched to accounts below.
                let accounts_known = database_url.as_deref().is_some_and(|u| !u.trim().is_empty());
                for owner in
                    unreachable_owners(&alerts, &settings.owners, &resources.clone().unwrap_or_default(), configs())
                        .into_iter()
                        .filter(|_| !accounts_known)
                {
                    report.add(Finding::warning(
                        "DUC243",
                        format!(
                            "owner `{owner}`: not in `owners:` in ductus.yaml and not an email address: its alerts reach someone only if a user has that name and an email (the engine checks at start)"
                        ),
                    ).hint("write the owner's email, or add the team to `owners:` in ductus.yaml"));
                }
            }
        },
    }
    // OTLP (`telemetry:` in ductus.yaml), with this environment's secrets; a broken file is
    // reported above.
    if let Ok(settings) = ductus_core::settings::Settings::load(root) {
        match settings.telemetry(&env) {
            Err(e) => {
                let finding = report.load_error(130, Severity::Error, format!("{e:#}"), &e, SETTINGS);
                report.add(finding);
            }
            Ok(t) => {
                if let Some(o) = t.otlp {
                    report.ok(format!(
                        "telemetry: OTLP to {} every {}{}",
                        o.shown(),
                        ductus_core::monitor::human(o.interval),
                        o.traces.map_or(String::new(), |t| format!(", traces of {}% of messages", t.sample * 100.0))
                    ));
                }
            }
        }
    }

    // The cold tier (1.3.6): `cold_stores` with this environment's secrets, and each interface's
    // `archive.cold.store` among them; a broken file is reported above.
    if let Ok(settings) = ductus_core::settings::Settings::load(root) {
        match settings.cold_stores(&env) {
            Err(e) => {
                let finding = report.load_error(130, Severity::Error, format!("{e:#}"), &e, SETTINGS);
                report.add(finding);
            }
            Ok(stores) => {
                for (name, store) in &stores {
                    report.ok(format!("cold store `{name}`: {}", store.describe()));
                }
                let official = ductus_runtime::extensions::get().cold.is_some();
                for c in configs().filter(|c| c.archive.enabled()) {
                    let Some(cold) =
                        ductus_core::archive::ArchivePolicy::cold_of(c.archive.policy(), &settings.archive)
                    else {
                        continue;
                    };
                    if !official {
                        report.add(
                            Finding::note(
                                "DUC246",
                                format!(
                                    "archive.cold (after {} to `{}`): this build has no cold tier, so its segments stay in Postgres",
                                    cold.after, cold.store
                                ),
                            )
                            .interface(&c.name)
                            .hint("the official build moves them; nothing else changes"),
                        );
                    } else if let Err(e) = ductus_core::cold::check_used(
                        cold,
                        &ductus_core::archive::Windows::resolve(c.archive.policy(), &settings.archive),
                        &stores,
                    ) {
                        report.add(Finding::error("DUC245", format!("{e:#}")).interface(&c.name));
                    }
                }
            }
        }
    }

    // Against the database the engines use, reading only: what the next start would refuse or
    // change. Without one, say what wasn't checked.
    let configs: Vec<&InterfaceConfig> = configs().collect();
    match database_url.filter(|u| !u.trim().is_empty()) {
        Some(url) => {
            let teams = ductus_core::settings::Settings::load(root).map(|s| s.owners).unwrap_or_default();
            check_database(report, &places, root, &url, &configs, &resources.clone().unwrap_or_default(), &teams).await
        }
        None => report.add(
            Finding::note(
                "DUC390",
                "not checked against a database (set DUCTUS_DATABASE_URL): lane changes, retention changes",
            )
            .hint("set DUCTUS_DATABASE_URL (or --database-url)"),
        ),
    }

    // TypeScript's errors, then the lints; never "valid" without a type check.
    match types {
        Types::Checked { version, diagnostics } => {
            for d in &diagnostics {
                report.add(Finding::diagnostic(d, root));
            }
            for d in &analysis.diagnostics {
                report.add(Finding::diagnostic(d, root));
            }
            if !diagnostics.iter().any(|d| d.is_error()) {
                report.ok(format!("types: no errors (TypeScript {version})"));
            }
        }
        Types::NotFound(missing) => {
            for d in &analysis.diagnostics {
                report.add(Finding::diagnostic(d, root));
            }
            let hint = format!(
                "install the whole package (its `typescript` folder beside ductus), or set {}",
                ductus_script::tsc::TSC_VARIABLE
            );
            report.add(Finding::error("DUC126", format!("types: not checked: {missing}")).hint(hint));
        }
        Types::Failed(e) => {
            for d in &analysis.diagnostics {
                report.add(Finding::diagnostic(d, root));
            }
            report.add(Finding::error("DUC127", format!("types: not checked: {e:#}")));
        }
    }
    Ok(())
}

/// What TypeScript's `tsc` said about the project's code.
enum Types {
    /// By `tsc` of `version`: its errors (none: the code type-checks).
    Checked { version: String, diagnostics: Vec<ductus_script::Diagnostic> },
    /// No `tsc` where ductus looks for one.
    NotFound(ductus_script::tsc::NotFound),
    /// It's there but didn't run, or crashed.
    Failed(anyhow::Error),
}

impl Types {
    /// `files` (the project's, on disk) with the SDK's `typings` (named `typings_key` in findings).
    fn check(files: &[String], typings: &str, typings_key: &str) -> Types {
        let tsc = match ductus_script::tsc::Tsc::find() {
            Ok(tsc) => tsc,
            Err(missing) => return Types::NotFound(missing),
        };
        let checked = tsc.version().and_then(|version| Ok((version, tsc.check(files, typings, typings_key)?)));
        match checked {
            Ok((version, diagnostics)) => Types::Checked { version, diagnostics },
            Err(e) => Types::Failed(e),
        }
    }
}

/// Each function the engine calls, where interface.yaml names it and where its code declares it
/// (`validate --json`'s `uses`, for an editor's code lenses and go-to-definition). Every interface
/// whose config loaded, valid or not: a function its file doesn't export has no `code` (DUC125
/// says why).
fn add_uses<'a>(
    root: &Path,
    report: &mut Report,
    places: &Places,
    configs: impl Iterator<Item = &'a InterfaceConfig>,
    analysis: &ductus_script::Analysis,
) {
    let exports: std::collections::HashMap<(&str, &str), &ductus_script::Export> =
        analysis.exports.iter().map(|e| ((e.module.as_str(), e.name.as_str()), e)).collect();
    for config in configs {
        let Some(file) = places.file(&config.name).map(str::to_string) else { continue };
        // Where each function is named, in `functions()`'s order: the `transform:` value, else the
        // `script:` value (it runs `transform` from that file), else the destination's key.
        let named: Vec<(Option<&str>, Vec<&str>)> = if config.responds() {
            vec![(None, vec!["script"])]
        } else {
            config
                .destinations()
                .map(|(name, d)| {
                    let mut at = config.destination_key(name);
                    match (&d.transform, &d.script) {
                        (Some(_), _) => at.push("transform"),
                        (None, Some(_)) => at.push("script"),
                        (None, None) => {}
                    }
                    (Some(name), at)
                })
                .collect()
        };
        for ((destination, at), function) in named.into_iter().zip(config.functions()) {
            let Some(function) = function else { continue }; // no code: messages go as they came
            let module = key(&function.module);
            let code = exports.get(&(module.as_str(), function.name.as_str())).map(|e| Place {
                file: relative(root, &e.file),
                line: e.line,
                column: e.column,
                end_line: None,
                end_column: None,
            });
            report.add_use(Use {
                interface: config.name.clone(),
                destination: destination.map(str::to_string),
                function: function.name,
                yaml: report.place(&file, &at),
                code,
            });
        }
    }
}

/// A key that read empty in every fixture of the interface's format (DUC207): what to say, and
/// where in interface.yaml.
struct KeyMissed {
    text: String,
    key: Vec<&'static str>,
}

/// The interface's keys (`ordering.key`, `dedupe.keys`) read from each file in its `fixtures/`
/// folder as the engine reads them at intake. A key is reported when it reads empty in every
/// fixture that is a message of the interface's format; files in another format (a test's
/// expected output) and folders say nothing either way, and no fixtures means nothing to say.
fn keys_missed_in_fixtures(config: &InterfaceConfig, dir: &Path) -> Vec<KeyMissed> {
    use ductus_runtime::keys;
    let ordering = config.ordering.key.as_ref().map_or(&[][..], |k| &k.0);
    let dedupe = config.dedupe.as_ref().map_or(&[][..], |d| &d.keys);
    if ordering.is_empty() && dedupe.is_empty() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(dir.join("fixtures")) else { return Vec::new() };
    let mut fixtures: Vec<(String, String)> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .filter_map(|p| Some((p.file_name()?.to_string_lossy().into_owned(), std::fs::read_to_string(&p).ok()?)))
        .collect();
    fixtures.sort();
    let mut missed = Vec::new();
    // As intake reads them: an ordering key's parts all or nothing, dedupe keys any one of them.
    for (paths, key, what, all) in [
        (ordering, vec!["ordering", "key"], "every message would wait in one lane", true),
        (dedupe, vec!["dedupe", "keys"], "no message would be checked for duplicates", false),
    ] {
        // A path that doesn't compile is the config check's error already.
        let Ok(compiled) = keys::compile_all(&config.format, paths) else { continue };
        if compiled.is_empty() {
            continue;
        }
        let mut read = Vec::new();
        for (name, text) in &fixtures {
            let document = keys::Document::new(&config.format, text);
            let values: Option<Vec<String>> = compiled.iter().map(|k| document.read(k)).collect();
            if let Some(values) = values {
                read.push(name.as_str());
                let found = |v: &String| !v.is_empty();
                let keyed = if all { values.iter().all(found) } else { values.iter().any(found) };
                if keyed {
                    read.clear();
                    break;
                }
            }
        }
        if read.is_empty() {
            continue;
        }
        let written = paths.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", ");
        let (noun, reads) = if paths.len() == 1 { ("key", "reads") } else { ("keys", "read") };
        let in_which = match read.as_slice() {
            [one] => format!("the fixture {one}"),
            few if few.len() <= 3 => format!("all {} fixtures ({})", few.len(), few.join(", ")),
            many => format!("all {} fixtures ({}, …)", many.len(), many[..3].join(", ")),
        };
        missed.push(KeyMissed {
            text: format!(
                "{} {noun} {written} {reads} empty in {in_which}: {what}; is the path right for the sender's messages?",
                key[0]
            ),
            key,
        });
    }
    missed
}

/// The interface's fixtures: (file name, text) of each file in its `fixtures/` folder, by name.
fn fixtures(dir: &Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(dir.join("fixtures")) else { return Vec::new() };
    let mut fixtures: Vec<(String, String)> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .filter_map(|p| Some((p.file_name()?.to_string_lossy().into_owned(), std::fs::read_to_string(&p).ok()?)))
        .collect();
    fixtures.sort();
    fixtures
}

/// Destinations whose `when:` lets none of the interface's fixtures through (DUC217), each with
/// what to say. Only fixtures that are messages of the interface's format count (a test's
/// expected output says nothing), and with none of those nothing is said: a fixture is a message
/// the sender sends, so a `when` that refuses every one is likely a wrong value or path.
fn whens_shut_in_fixtures(config: &InterfaceConfig, dir: &Path) -> Vec<(String, String)> {
    let whens = config.whens();
    if whens.iter().all(Option::is_none) {
        return Vec::new();
    }
    let fixtures = fixtures(dir);
    // A message of the format: one the key reader can parse (`read` is None for anything else).
    let probe =
        ductus_core::keys::compile(&config.format, &ductus_core::keys::KeyPart::Path(probe_path(&config.format)));
    let messages: Vec<&(String, String)> = fixtures
        .iter()
        .filter(|(_, text)| match &probe {
            Ok(path) => ductus_runtime::keys::Document::new(&config.format, text).read(path).is_some(),
            Err(_) => !text.trim().is_empty(),
        })
        .collect();
    if messages.is_empty() {
        return Vec::new();
    }
    let mut shut = Vec::new();
    for ((name, _), when) in config.destinations().zip(&whens) {
        let Some(when) = when else { continue };
        let reasons: Vec<String> =
            messages.iter().filter_map(|(_, text)| when.refuses_text(&config.format, text)).collect();
        if reasons.len() < messages.len() {
            continue; // one gets through
        }
        let first = reasons[0].trim_start_matches("when: ");
        let count = match messages.len() {
            1 => format!("the fixture {}", messages[0].0),
            n => format!("any of the {n} fixtures"),
        };
        shut.push((
            name.to_string(),
            format!("destination `{name}`'s `when` lets none of {count} through ({}{first}): every message would be filtered for it", if messages.len() > 1 { "the first: " } else { "" }),
        ));
    }
    shut
}

/// A path that exists in every format the key reader parses, to tell its messages from other
/// files: any field reads `Some` in a message of the format and `None` in anything else.
fn probe_path(format: &ductus_core::format::Format) -> String {
    use ductus_core::format::Format;
    match format {
        Format::Hl7 => "MSH-9",
        Format::Json => "probe",
        Format::Xml(_) => "probe",
        Format::Csv(_) => "1",
        _ => "probe",
    }
    .to_string()
}

/// Where in interface.yaml a code loading error points: the destination whose function its file
/// doesn't export (its `transform`, else its `script`), the key part naming a key function its
/// file doesn't export, the destination whose own file the error names (its `script`), else the
/// interface's `script`.
fn function_key<'a>(config: &'a InterfaceConfig, error: &str) -> Vec<&'a str> {
    let missing = error.split_once("must export a function named `").and_then(|(_, rest)| rest.split('`').next());
    for (at, part) in key_parts_at(config) {
        if let ductus_core::keys::KeyPart::Script(k) = part
            && missing == Some(k.function.as_str())
            && error.contains(&config.dir.join(&k.script).display().to_string())
        {
            return at;
        }
    }
    let functions = config.functions();
    let destinations: Vec<_> = config.destinations().zip(functions.iter()).collect();
    for &((name, d), f) in &destinations {
        let Some(f) = f else { continue };
        if missing == Some(f.name.as_str()) && error.contains(&f.module.display().to_string()) {
            let key = if d.transform.is_some() { "transform" } else { "script" };
            if d.transform.is_some() || d.script.is_some() {
                return [config.destination_key(name), vec![key]].concat();
            }
        }
    }
    for &((name, d), _) in &destinations {
        let named =
            d.script.as_ref().and_then(|s| s.file_name()).is_some_and(|f| error.contains(&*f.to_string_lossy()));
        if named {
            return [config.destination_key(name), vec!["script"]].concat();
        }
    }
    vec!["script"]
}

/// Each part of an interface's keys with its place in interface.yaml: `ordering.key` (`.n` when
/// it has several parts), `dedupe.keys.n`. (Places past the 16th part point at the key itself.)
fn key_parts_at(config: &InterfaceConfig) -> Vec<(Vec<&'static str>, &ductus_core::keys::KeyPart)> {
    const INDEX: [&str; 16] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15"];
    let at = |setting: [&'static str; 2], i: Option<usize>| -> Vec<&'static str> {
        setting.into_iter().chain(i.and_then(|i| INDEX.get(i).copied())).collect()
    };
    let mut out = Vec::new();
    if let Some(key) = &config.ordering.key {
        let several = key.0.len() > 1;
        out.extend(key.0.iter().enumerate().map(|(i, p)| (at(["ordering", "key"], several.then_some(i)), p)));
    }
    if let Some(dedupe) = &config.dedupe {
        out.extend(dedupe.keys.iter().enumerate().map(|(i, p)| (at(["dedupe", "keys"], Some(i)), p)));
    }
    out
}

/// What a key function (`{ script: key.ts }`) does that it mustn't (DUC208): answer a promise, or
/// wait for anything (`await`, `db()`, `api()`, `fetch()`), each with where. A key is read while the
/// sender waits for its ACK, on one thread for every interface's keys.
fn key_function_problems(
    config: &InterfaceConfig,
    analysis: &ductus_script::Analysis,
) -> Vec<(String, String, u32, u32)> {
    let mut found = Vec::new();
    for (module, k) in config.key_functions().into_iter().zip(config.key_scripts()) {
        let module = key(&module.module);
        let Some(export) = analysis.exports.iter().find(|e| e.module == module && e.name == k.function) else {
            continue; // not exported: the load says so (DUC125)
        };
        if export.r#async {
            let text = format!(
                "key function `{}` is async: a key is read while the sender waits for its ACK, so it can't wait for anything; make it a plain function that returns the key",
                k.function
            );
            found.push((text, export.file.clone(), export.line, export.column));
        }
        for wait in &export.waits {
            let text = format!(
                "{} in key function `{}`: a key is read while the sender waits for its ACK, so it can't wait for anything; read the key from the message alone (look values up in a destination's code instead)",
                wait.what, k.function
            );
            found.push((text, export.file.clone(), wait.line, wait.column));
        }
    }
    found
}

/// "adt: lanes go from 64 to 32: the 412 messages waiting are sent first, …" (`DUC311`).
fn lane_change_line(c: &ductus_runtime::lanes::Change, waiting: i64) -> String {
    let before = match c.before {
        Some(b) => format!("from {b} "),
        None => String::new(),
    };
    let key = if c.key_changed { " (`ordering.key` changed)" } else { "" };
    let adopted = if c.adopted { " (taking in lanes this version didn't record)" } else { "" };
    let what = match waiting {
        0 => "nothing waits, so the new lanes are used at once".to_string(),
        1 => "the 1 message waiting is sent first, and a key's new messages wait behind its older ones".to_string(),
        n => format!("the {n} messages waiting are sent first, and a key's new messages wait behind its older ones"),
    };
    format!("{}: lanes go {before}to {}{key}{adopted}: {what}", c.interface, c.now)
}

/// `validate` against a database, reading only (it may run with a newer binary than the engines
/// there, before deploying it): what the next start would do with each interface's lanes,
/// retention changes running, waiting for a confirmation, or that the next start would begin, and
/// archive windows that would wait for one.
async fn check_database(
    report: &mut Report,
    places: &Places<'_>,
    root: &Path,
    url: &str,
    configs: &[&InterfaceConfig],
    resources: &ductus_core::Resources,
    teams: &BTreeMap<String, ductus_core::alerts::OwnerContact>,
) {
    use ductus_runtime::lanes::{self, Wanted};
    use std::collections::HashMap;
    let store = match ductus_store::Store::connect_read_only(url).await {
        Ok(s) => s,
        Err(e) => return report.add(Finding::error("DUC300", format!("database: {e:#}"))),
    };
    match ductus_runtime::database_security(&store, url).await {
        Ok(s) if s.warns() => report.add(
            Finding::warning(
                "DUC301",
                format!(
                    "database: {s}; whoever answers at its address is believed: add sslmode=verify-full to DUCTUS_DATABASE_URL (sslrootcert=/path/ca.pem for a private CA)"
                ),
            )
            .hint("add sslmode=verify-full to DUCTUS_DATABASE_URL (sslrootcert=/path/ca.pem for a private CA)"),
        ),
        Ok(s) if s.local && !s.verified() => report.ok(format!("database: {s} (on this machine)")),
        Ok(s) => report.ok(format!("database: {s}")),
        Err(e) => report.add(Finding::warning(
            "DUC302",
            format!("database: couldn't read how the connection is protected: {e:#}"),
        )),
    }
    // Before a first install (`ductus upgrade --check` runs this too): no tables to read yet.
    if !store.has_table("deliveries").await.unwrap_or(false) {
        report.ok("database: new (no engine has run on it yet): no messages wait, no retention is applied");
        return;
    }
    check_owners(report, &store, configs, resources, teams).await;
    // A finding about one interface, at a key of its interface.yaml.
    let about = |report: &Report, finding: Finding, interface: &str, key: &[&str]| match places.file(interface) {
        Some(file) => report.at_key(finding.interface(interface), file, key),
        None => finding.interface(interface),
    };
    // Lanes: what the next start would do with each interface's `ordering` (never a refusal).
    let wanted: Vec<Wanted> = configs.iter().filter_map(|c| Wanted::of(c)).collect();
    if !store.has_table("lane_generations").await.unwrap_or(false) {
        report.add(Finding::note(
            "DUC391",
            "no engine of this version has run on this database yet: a change of an interface's lanes is told at its first start (and never refused)",
        ));
    } else {
        match lanes::read(&store, &wanted).await {
            Err(e) => report.add(Finding::error("DUC304", format!("database: reading lanes: {e:#}"))),
            Ok(decided) => {
                let changing: Vec<String> =
                    decided.layouts.iter().filter(|(_, l)| l.changing()).map(|(name, _)| name.clone()).collect();
                let waiting: HashMap<String, i64> = if changing.is_empty() {
                    HashMap::new()
                } else {
                    store.waiting_by_interface(&changing).await.map(|v| v.into_iter().collect()).unwrap_or_default()
                };
                for name in wanted.iter().map(|w| &w.interface).filter(|n| changing.contains(n)) {
                    let waiting = waiting.get(name).copied().unwrap_or(0);
                    let line = match decided.changes.iter().find(|c| &c.interface == name) {
                        Some(c) => lane_change_line(c, waiting),
                        None => format!(
                            "{name}: still sending what waits in its old lanes ({waiting} message{} waiting); new messages are already stored in the new ones",
                            if waiting == 1 { "" } else { "s" }
                        ),
                    };
                    report.add(about(report, Finding::note("DUC311", line), name, &["ordering"]));
                }
                if changing.is_empty() {
                    report.ok("database: every interface's lanes are as configured");
                }
            }
        }
    }
    // Retention: what the engine does with each interface's configured value at its next start.
    let settings = ductus_core::settings::Settings::load(root).ok();
    match store.retention().await {
        Err(e) => report.add(Finding::warning("DUC309", format!("database: reading retention: {e:#}"))),
        Ok(states) => {
            let states: HashMap<&str, &ductus_store::RetentionState> =
                states.iter().map(|s| (s.interface.as_str(), s)).collect();
            for c in configs.iter().filter(|c| !c.responds()) {
                let Some(state) = states.get(c.name.as_str()) else { continue };
                let default = settings.as_ref().map_or(ductus_core::Retention::DEFAULT, |s| s.retention);
                let wanted = c.retention.unwrap_or(default).days() as ductus_store::Tier;
                let window = |days: ductus_store::Tier| format!("{}w", days / 7);
                if let Some(from) = state.changing_from {
                    let left = state.rows_left.map(|n| format!(", ~{n} rows left")).unwrap_or_default();
                    let finding = Finding::warning(
                        "DUC306",
                        format!(
                            "{}: a retention change from {} to {} is still running{left}",
                            c.name,
                            window(from),
                            window(state.days)
                        ),
                    );
                    report.add(about(report, finding, &c.name, &["retention"]));
                }
                if wanted < state.days && state.confirmed != Some(wanted) {
                    let finding = Finding::warning(
                        "DUC307",
                        format!(
                            "{}: retention {} is shorter than the {} applied: it deletes messages, so it waits for `ductus retention confirm {}`",
                            c.name,
                            window(wanted),
                            window(state.days),
                            c.name
                        ),
                    )
                    .hint(format!("ductus retention confirm {}", c.name));
                    report.add(about(report, finding, &c.name, &["retention"]));
                } else if wanted != state.days && state.changing_from.is_none() {
                    let finding = Finding::warning(
                        "DUC308",
                        format!(
                            "{}: retention changes from {} to {} at the next start (its messages move in the background)",
                            c.name,
                            window(state.days),
                            window(wanted)
                        ),
                    );
                    report.add(about(report, finding, &c.name, &["retention"]));
                }
            }
        }
    }
    // The archive's windows (1.3.3): shorter ones on an archive that holds messages wait. Skipped
    // on a database no 1.3.3 engine has run on (every archive there keeps everything; the first
    // start says what waits).
    if !store.has_table("archive_months").await.unwrap_or(false) {
        return;
    }
    let defaults = settings.as_ref().map(|s| s.archive.clone()).unwrap_or_default();
    match store.archive_progress().await {
        Err(e) => report.add(Finding::warning("DUC309", format!("database: reading the archive's windows: {e:#}"))),
        Ok(progress) => {
            for c in configs.iter().filter(|c| c.archive.enabled()) {
                let Some(p) = progress.iter().find(|p| p.interface == c.name) else { continue };
                let wanted = ductus_runtime::retention::store_windows(&c.name, c.archive.policy(), &defaults);
                let applied = p.windows();
                if p.messages == 0 || wanted == applied || wanted.keeps_at_least(&applied) {
                    continue;
                }
                let describe = ductus_runtime::retention::describe_windows;
                let finding = Finding::warning(
                    "DUC312",
                    format!(
                        "{}: archive windows {} would delete sooner than the {} applied: they wait for `ductus retention confirm {}` (nothing is deleted from its archive meanwhile)",
                        c.name,
                        describe(&wanted),
                        describe(&applied),
                        c.name
                    ),
                )
                .hint(format!("ductus retention confirm {}", c.name));
                report.add(about(report, finding, &c.name, &["archive"]));
            }
        }
    }
}

/// Owners matched to the accounts in the database, as `ductus owners` does: warnings only (an
/// owner never makes a project invalid; `ductus owners --check` is the gate).
async fn check_owners(
    report: &mut Report,
    store: &ductus_store::Store,
    configs: &[&InterfaceConfig],
    resources: &ductus_core::Resources,
    teams: &BTreeMap<String, ductus_core::alerts::OwnerContact>,
) {
    use ductus_core::owners::{self, Reach};
    let accounts = match store.accounts().await {
        Ok(a) => a,
        Err(e) => return report.add(Finding::warning("DUC310", format!("owners: couldn't read the accounts: {e:#}"))),
    };
    let people = ductus_runtime::alerts::people(&accounts.users, &accounts.former);
    for (owner, _) in owners::by_owner(owners::owned(configs.iter().copied(), resources)) {
        if owner.is_empty() {
            continue;
        }
        let reach = owners::reach(&owner, &people, teams);
        let (line, hint) = match (&reach, owners::advice(&owner, &reach, &people)) {
            (_, Some(advice)) => match advice.to {
                Some(to) => {
                    let fix = owners::fix(&owner, &to);
                    (format!("{}: `{fix}`", advice.text), Some(fix))
                }
                None => (advice.text, None),
            },
            (Reach::Disabled(u), None) => (format!("the account {u} is disabled: move what they own"), None),
            (Reach::Several(n), None) => (format!("names {n} accounts: write the email of the one meant"), None),
            (Reach::Nobody, None) => (
                "not an account, a team in `owners:` or an email address: write their email, or add the team to `owners:` in ductus.yaml".into(),
                None,
            ),
            _ => continue,
        };
        let finding = Finding::warning("DUC244", format!("owner `{owner}`: {line}"));
        report.add(match hint {
            Some(h) => finding.hint(h),
            None => finding,
        });
    }
}

/// Owners that alerts sent to `owner` can't reach from what's in the project (users live in the
/// database, so a user's name may still reach someone).
fn unreachable_owners<'a>(
    alerts: &ductus_core::alerts::AlertSettings,
    directory: &BTreeMap<String, ductus_core::alerts::OwnerContact>,
    resources: &ductus_core::Resources,
    configs: impl Iterator<Item = &'a InterfaceConfig> + Clone,
) -> Vec<String> {
    use ductus_core::alerts::OWNER;
    let to_owner = alerts.rules.iter().any(|r| r.to.iter().any(|t| t == OWNER))
        || configs.clone().any(|c| c.alert.to.iter().any(|t| t == OWNER));
    if !to_owner {
        return Vec::new();
    }
    ductus_core::owners::by_owner(ductus_core::owners::owned(configs, resources))
        .into_iter()
        .map(|(owner, _)| owner)
        .filter(|o| !o.is_empty() && ductus_core::alerts::owner_addresses(o, &[], directory).is_none())
        .collect()
}

/// `ductus alerts test <channel>`: a test notification from ductus.yaml, without an engine.
pub async fn test_alert(root: &Path, env: &str, channel: &str) -> Result<()> {
    let environment = Environment::load(root, env)?;
    let settings = ductus_core::settings::Settings::load(root)?;
    let Some(alerts) = settings.alerts(&environment)? else {
        anyhow::bail!("ductus.yaml has no `alerts:`");
    };
    let resources = ductus_core::Resources::load(root, &environment)?;
    let certificates = std::sync::Arc::new(ductus_runtime::tls::Certificates::load(&resources.certificates)?);
    let alerts = ductus_runtime::alerts::Alerts::new(alerts, settings.owners, env, certificates)?;
    alerts.test(channel).await?;
    println!("sent a test notification to `{channel}`");
    Ok(())
}

/// The databases and APIs each interface's code uses (`db("...")`, `api("...")`, through its
/// imports).
pub(crate) fn code_uses(root: &Path, interfaces: &[InterfaceDir]) -> Result<ductus_core::impact::CodeUses> {
    let dirs: Vec<&Path> = interfaces.iter().map(|i| i.dir.as_path()).collect();
    let configs: Vec<&InterfaceConfig> = interfaces.iter().filter_map(|i| i.config.as_ref().ok()).collect();
    ductus_runtime::project::code_uses(root, &dirs, &configs)
}

/// As [`code_uses`], with where each use is written and who loads which shared file.
fn project_code(root: &Path, interfaces: &[InterfaceDir]) -> Result<ductus_runtime::project::ProjectCode> {
    let dirs: Vec<&Path> = interfaces.iter().map(|i| i.dir.as_path()).collect();
    let configs: Vec<&InterfaceConfig> = interfaces.iter().filter_map(|i| i.config.as_ref().ok()).collect();
    ductus_runtime::project::project_code(root, &dirs, &configs)
}

/// `--limit N` on a report printed for a terminal: the first N things, then a line saying how many
/// more there are; 0 lists all (the default). Counts and the exit code stay over all of them.
#[derive(Clone, Copy, Default)]
pub struct Limit(pub usize);

impl Limit {
    /// Is the `n`th thing (from 0) printed?
    pub fn shows(self, n: usize) -> bool {
        self.0 == 0 || n < self.0
    }

    /// After the list: how many of `total` weren't printed, if any.
    pub fn more(self, total: usize, what: &str) {
        if self.0 != 0 && total > self.0 {
            println!("\n… and {} more {what} (--limit 0 lists them all)", total - self.0);
        }
    }
}

/// `ductus impact`: every interface a vendor, application or host touches, how, and where to
/// look. Returns false if some interfaces couldn't be checked (their config doesn't load).
pub async fn impact(
    root: &Path,
    env: &str,
    query: ductus_core::impact::Query,
    resolve: bool,
    limit: Limit,
) -> Result<bool> {
    use ductus_core::impact::{self, Query};
    let environment = Environment::load(root, env)?;
    let interfaces = interface_dirs(root, &environment)?;
    let resources = ductus_core::Resources::load(root, &environment)?;
    println!("environment: {env}");
    let mut complete = true;
    for i in &interfaces {
        if let Err(e) = &i.config {
            complete = false;
            println!("✗ {}: not checked, its config doesn't load: {}", i.label(), first_line(&format!("{e:#}")));
        }
    }
    let configs: Vec<&InterfaceConfig> = interfaces.iter().filter_map(|i| i.config.as_ref().ok()).collect();
    let code = code_uses(root, &interfaces)?;

    let lookup = |name: &str| -> Vec<std::net::IpAddr> {
        use std::net::ToSocketAddrs;
        if !resolve {
            return Vec::new();
        }
        let mut ips: Vec<_> = (name, 0).to_socket_addrs().map(|a| a.map(|s| s.ip()).collect()).unwrap_or_default();
        ips.sort();
        ips.dedup();
        ips
    };
    let hits = impact::impact(configs.iter().copied(), &resources, &code, &query, &lookup);

    let affected: std::collections::BTreeSet<&str> = hits.iter().map(|h| h.interface.as_str()).collect();
    println!("{query}: {} interface(s) affected, of {}\n", affected.len(), configs.len());
    let width = hits.iter().map(|h| h.role.chars().count()).max().unwrap_or(0);
    let owned = |owner: &str| if owner.is_empty() { String::new() } else { format!("  (owner: {owner})") };
    let (mut last, mut heading_owner, mut listed) = ("", "", 0);
    for h in &hits {
        if h.interface != last {
            // Each interface's hits come together: the limit counts interfaces.
            if !limit.shows(listed) {
                break;
            }
            listed += 1;
            if !last.is_empty() {
                println!();
            }
            println!("{}{}", h.interface, owned(&h.owner));
            (last, heading_owner) = (&h.interface, &h.owner);
        }
        // A destination with an owner of its own says so.
        let own = if h.owner != heading_owner { owned(&h.owner) } else { String::new() };
        println!("  {:<width$}  {}{own}", h.role, h.reason);
        for e in &h.endpoints {
            println!("  {:<width$}  → {e}", "");
        }
    }
    limit.more(affected.len(), "interfaces");
    if hits.is_empty() {
        match &query {
            Query::Vendor(_) | Query::Application(_) => {
                let known = impact::known_values(configs.iter().copied(), &resources, &query);
                let what = if matches!(query, Query::Vendor(_)) { "vendors" } else { "applications" };
                if known.is_empty() {
                    println!(
                        "no {what} are named in this project yet (`about:` in interface.yaml, `vendor`/`application` in resources.yaml)"
                    );
                } else {
                    println!("known {what}: {}", known.join(", "));
                }
            }
            Query::Host(_) => {}
        }
    }
    if matches!(query, Query::Host(_)) && !resolve {
        println!(
            "\nnote: host names in the config were compared as written; add --resolve to look them up and match by address"
        );
    }
    let unnamed = configs.iter().filter(|c| !impact::about_gaps(c, &resources).is_empty()).count();
    if unnamed > 0 && !matches!(query, Query::Host(_)) {
        println!(
            "\nnote: {unnamed} interface(s) don't name every system they connect (see `ductus validate`); they may be missing here"
        );
    }
    Ok(complete)
}

/// The shared code of the project at `root`, with who uses each file and export.
pub fn shared_code(root: &Path, env: &str) -> Result<ductus_core::assets::Code> {
    let interfaces = interface_dirs(root, &Environment::load(root, env)?)?;
    Ok(project_code(root, &interfaces)?.assets)
}

/// What `ductus assets` lists.
pub struct AssetsWanted {
    /// One asset, by name; every one with none.
    pub name: Option<String>,
    pub kind: Option<ductus_core::assets::AssetKind>,
    pub unused: bool,
    pub json: bool,
    pub limit: Limit,
}

/// `ductus assets`: every shared thing with what uses it, or one in full. Returns false when an
/// interface's config doesn't load (its uses aren't known) or nothing has the name asked for.
pub fn assets(root: &Path, env: &str, wanted: &AssetsWanted) -> Result<bool> {
    use ductus_core::assets::{self, Asset};
    let environment = Environment::load(root, env)?;
    let interfaces = interface_dirs(root, &environment)?;
    let resources = ductus_core::Resources::load(root, &environment)?;
    let settings = ductus_core::settings::Settings::load(root)?;
    let (alerts, telemetry) = (settings.alerts(&environment)?, settings.telemetry(&environment)?);
    let engine = assets::engine_uses(&settings, alerts.as_ref(), telemetry.otlp.as_ref());
    let configs: Vec<&InterfaceConfig> = interfaces.iter().filter_map(|i| i.config.as_ref().ok()).collect();
    let code = project_code(root, &interfaces)?;
    let all = assets::assets(configs.iter().copied(), &resources, &code.assets, &engine);
    let named = wanted.name.as_deref();
    let shown: Vec<&Asset> = all
        .iter()
        .filter(|a| named.is_none_or(|n| a.name == n))
        .filter(|a| wanted.kind.is_none_or(|k| a.kind == k))
        .filter(|a| !wanted.unused || a.is_unused())
        .collect();
    let broken: Vec<&InterfaceDir> = interfaces.iter().filter(|i| i.config.is_err()).collect();
    let found = named.is_none() || !shown.is_empty();
    if wanted.json {
        let given = |s: &str| (!s.is_empty()).then(|| s.to_string());
        let out: Vec<_> = shown
            .iter()
            .map(|a| {
                let uses: Vec<_> = a
                    .uses
                    .iter()
                    .map(|u| serde_json::json!({"interface": u.interface, "owner": given(&u.owner), "how": u.how}))
                    .collect();
                let fed: Vec<_> = a
                    .fed
                    .iter()
                    .map(|f| serde_json::json!({"interface": f.interface, "owner": given(&f.owner), "path": f.path}))
                    .collect();
                let exports: Vec<_> = a
                    .exports
                    .iter()
                    .map(|e| {
                        serde_json::json!({
                            "name": e.name, "line": e.line, "shape": e.shape, "deprecated": e.deprecated,
                            "interfaces": e.users, "others": e.others, "inside": e.inside, "unused": e.is_unused(),
                        })
                    })
                    .collect();
                serde_json::json!({
                    "kind": a.kind.slug(), "name": a.name, "application": a.system.application,
                    "vendor": a.system.vendor, "owner": given(&a.owner), "endpoints": a.endpoints,
                    "uses": uses, "engine": a.engine, "feeds": fed, "unused": a.is_unused(),
                    "exports": exports,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&out)?);
        for i in &broken {
            eprintln!("not checked, its config doesn't load: {}", i.label());
        }
        return Ok(broken.is_empty() && found);
    }
    println!("environment: {env}");
    for i in &broken {
        let Err(e) = &i.config else { continue };
        println!("✗ {}: not checked, its config doesn't load: {}", i.label(), first_line(&format!("{e:#}")));
    }
    if let Some(name) = named {
        for a in &shown {
            print_asset(a, wanted.limit);
        }
        if shown.is_empty() {
            println!("no asset named `{name}` (`ductus assets` lists them all)");
        }
    } else {
        print_assets(&shown, all.len(), wanted);
        if wanted.unused && wanted.kind.is_none_or(|k| k == assets::AssetKind::Code) {
            print_unused_exports(&all, wanted.limit);
        }
    }
    if shown.iter().any(|a| a.is_unused() || a.unused_exports().next().is_some()) {
        println!(
            "\nnote: \"unused\" is what the project's files show: a name worked out in code (`db(name)`) can't be seen, \
             nor can another project that shares the file"
        );
    }
    Ok(broken.is_empty() && found)
}

/// What `ductus find` looks for.
pub struct FindWanted {
    pub words: String,
    pub group: Option<ductus_core::find::Group>,
    pub json: bool,
    /// Of each group.
    pub limit: Limit,
}

/// `ductus find`: everything the project says with every word in it. Returns false when nothing does.
pub fn find(root: &Path, env: &str, wanted: &FindWanted) -> Result<bool> {
    use ductus_core::find::{self, Hit, Words};
    use ductus_runtime::project::{SearchedInterface, find_in_files};
    let Some(words) = Words::new(&wanted.words) else { bail!("say what to find: `ductus find lab01`") };
    let environment = Environment::load(root, env)?;
    let interfaces = interface_dirs(root, &environment)?;
    // A file that doesn't load (a secret not set here) is still searched as text: that may be why
    // someone is looking. Only the names it would give are missing.
    let resources = ductus_core::Resources::load(root, &environment).unwrap_or_else(|e| {
        eprintln!("resources.yaml: it doesn't load, so its entries weren't searched by name: {}", e.root_cause());
        ductus_core::Resources::default()
    });
    let configs: Vec<&InterfaceConfig> = interfaces.iter().filter_map(|i| i.config.as_ref().ok()).collect();
    let code = project_code(root, &interfaces)?;
    let assets = ductus_core::assets::assets(configs.iter().copied(), &resources, &code.assets, &[]);

    let mut hits = find::names(&words, configs, &assets);
    let labels: Vec<String> = interfaces.iter().map(InterfaceDir::label).collect();
    let dirs: Vec<SearchedInterface> =
        labels.iter().zip(&interfaces).map(|(name, i)| SearchedInterface { name, dir: &i.dir }).collect();
    let shared: Vec<String> = code.assets.shared.keys().cloned().collect();
    let own = ductus_core::project_files::ProjectFiles::read(root, env)?;
    let (more, skipped) = find_in_files(&words, root, &own, &dirs, &shared);
    hits.extend(more);
    hits.retain(|h| wanted.group.is_none_or(|g| h.group == g));

    for i in interfaces.iter().filter(|i| i.config.is_err()) {
        eprintln!("{}: its config doesn't load, so only its files' lines were searched", i.label());
    }
    for path in &skipped {
        eprintln!("{path}: not searched, it couldn't be read");
    }
    if wanted.json {
        let out: Vec<_> = hits
            .iter()
            .map(|h| {
                serde_json::json!({
                    "group": h.group.slug(), "name": h.name, "detail": h.detail, "interface": h.interface,
                    "asset": h.asset.map(|k| k.slug()), "file": h.place.as_ref().map(|p| &p.0),
                    "line": h.place.as_ref().map(|p| p.1),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(!hits.is_empty());
    }
    if hits.is_empty() {
        println!("nothing has `{}` in it (messages aren't searched here: `ductus search` is for those)", wanted.words);
        return Ok(false);
    }
    for (n, group) in hits.chunk_by(|a, b| a.group == b.group).enumerate() {
        println!("{}{} ({})", if n == 0 { "" } else { "\n" }, group[0].group.label(), group.len());
        let first = |h: &Hit| match &h.place {
            Some((file, line)) => format!("{file}:{line}"),
            None => h.name.clone(),
        };
        let shown: Vec<(&Hit, String)> =
            group.iter().enumerate().filter(|(n, _)| wanted.limit.shows(*n)).map(|(_, h)| (h, first(h))).collect();
        let width = shown.iter().map(|(_, f)| f.chars().count()).max().unwrap_or(0);
        for (h, first) in shown {
            let whose = h.interface.as_deref().filter(|i| h.place.is_none() && *i != h.name);
            let says = match (&h.place, whose) {
                (Some(_), _) if h.detail.is_empty() => h.name.clone(),
                (Some(_), _) => h.detail.clone(),
                (None, Some(i)) if h.detail.is_empty() => format!("of {i}"),
                (None, Some(i)) => format!("of {i}  {}", h.detail),
                (None, None) => h.detail.clone(),
            };
            println!("{}", format!("  {first:<width$}  {says}").trim_end());
        }
        wanted.limit.more(group.len(), group[0].group.label());
    }
    Ok(true)
}

/// The list: a line each, by kind.
fn print_assets(shown: &[&ductus_core::assets::Asset], total: usize, wanted: &AssetsWanted) {
    let what = if wanted.unused { "unused of " } else { "" };
    if shown.len() == total {
        println!("{total} asset(s)");
    } else {
        println!("{} {}{total} asset(s)", shown.len(), if what.is_empty() { "of " } else { what });
    }
    let width = shown.iter().map(|a| a.name.chars().count()).max().unwrap_or(0);
    let mut kind = None;
    for (n, a) in shown.iter().enumerate() {
        if !wanted.limit.shows(n) {
            break;
        }
        if kind != Some(a.kind) {
            println!("\n{}", a.kind.label());
            kind = Some(a.kind);
        }
        let mut says = match (a.users().len(), a.engine.len()) {
            (0, 0) => "unused".to_string(),
            (0, _) => "used by the engine's settings".to_string(),
            (1, _) => "1 interface".to_string(),
            (n, _) => format!("{n} interfaces"),
        };
        if !a.fed.is_empty() {
            says.push_str(&format!(", feeding {} more", a.fed.len()));
        }
        let system = if a.system.is_known() { format!("  {}", a.system.label()) } else { String::new() };
        let owner = if a.owner.is_empty() { String::new() } else { format!("  (owner: {})", a.owner) };
        println!("  {:<width$}  {says}{system}{owner}", a.name);
    }
    wanted.limit.more(shown.len(), "assets");
}

/// What files that are used export and nothing uses, a line for each file (`ductus assets --unused`).
fn print_unused_exports(all: &[ductus_core::assets::Asset], limit: Limit) {
    let files: Vec<(&str, Vec<&str>)> = all
        .iter()
        .map(|a| (a.name.as_str(), a.unused_exports().map(|e| e.name.as_str()).collect::<Vec<_>>()))
        .filter(|(_, names)| !names.is_empty())
        .collect();
    if files.is_empty() {
        return;
    }
    println!("\nexports nothing uses, in files something does:");
    let width = files.iter().map(|(f, _)| f.chars().count()).max().unwrap_or(0);
    for (_, (file, names)) in files.iter().enumerate().take_while(|(n, _)| limit.shows(*n)) {
        println!("  {file:<width$}  {}", names.join(", "));
    }
    limit.more(files.len(), "files");
}

/// What a shared file exports, each with who imports it.
fn print_exports(a: &ductus_core::assets::Asset, limit: Limit) {
    if a.exports.is_empty() {
        return;
    }
    println!("\nexports:");
    let width = a.exports.iter().map(|e| e.name.chars().count()).max().unwrap_or(0);
    for (_, e) in a.exports.iter().enumerate().take_while(|(n, _)| limit.shows(*n)) {
        let some = |names: &std::collections::BTreeSet<String>| {
            let first: Vec<&str> = names.iter().take(3).map(String::as_str).collect();
            let more = names.len() - first.len();
            format!("{}{}", first.join(", "), if more > 0 { format!(" and {more} more") } else { String::new() })
        };
        let says = match (e.users.is_empty(), e.inside, e.others.is_empty()) {
            (false, ..) => format!("used by {}", some(&e.users)),
            (true, true, _) => "used only inside this file".to_string(),
            (true, false, false) => format!("unused: only {} imports it", some(&e.others)),
            (true, false, true) => "unused".to_string(),
        };
        let deprecated = match e.deprecated.as_deref() {
            None => String::new(),
            Some("") => "  (deprecated)".to_string(),
            Some(why) => format!("  (deprecated: {why})"),
        };
        println!("  {:<width$}  {says}{deprecated}", e.name);
    }
    limit.more(a.exports.len(), "exports");
}

/// One asset in full: where it is, who uses it and how, and what those feed.
fn print_asset(a: &ductus_core::assets::Asset, limit: Limit) {
    let owned = |owner: &str| if owner.is_empty() { String::new() } else { format!("  (owner: {owner})") };
    let system = if a.system.is_known() { format!(": {}", a.system.label()) } else { String::new() };
    println!("\n{} {}{system}{}", a.kind.label(), a.name, owned(&a.owner));
    for e in &a.endpoints {
        println!("  → {e}");
    }
    if a.is_unused() {
        println!("\nnothing found uses it");
        print_exports(a, limit);
        return;
    }
    for how in &a.engine {
        println!("  {how}");
    }
    if !a.uses.is_empty() {
        println!("\nused by {} interface(s):", a.users().len());
    }
    let width = a.uses.iter().map(|u| u.interface.chars().count()).max().unwrap_or(0);
    let (mut last, mut listed) = ("", 0);
    for u in &a.uses {
        let new = u.interface != last;
        if new {
            if !limit.shows(listed) {
                break;
            }
            listed += 1;
            last = &u.interface;
        }
        println!("  {:<width$}  {}{}", if new { u.interface.as_str() } else { "" }, u.how, owned(&u.owner));
    }
    limit.more(a.users().len(), "interfaces");
    if !a.fed.is_empty() {
        println!("\nwhich feed {} more:", a.fed.len());
        for (n, f) in a.fed.iter().enumerate() {
            if !limit.shows(n) {
                break;
            }
            println!("  {}{}", f.path, owned(&f.owner));
        }
        limit.more(a.fed.len(), "interfaces");
    }
    print_exports(a, limit);
}

/// `ductus docs`: the company-defined documentation fields (docs-schema.yaml) and their values
/// for every interface, destination and resources.yaml entry. Returns false when `missing`
/// finds required values that aren't there (or something doesn't load).
pub fn docs(root: &Path, env: &str, only_missing: bool, json: bool, limit: Limit) -> Result<bool> {
    use ductus_core::docs;
    let environment = Environment::load(root, env)?;
    let interfaces = interface_dirs(root, &environment)?;
    let resources = ductus_core::Resources::load(root, &environment)?;
    let schema = docs::Schema::load(root)?;
    let configs: Vec<&InterfaceConfig> = interfaces.iter().filter_map(|i| i.config.as_ref().ok()).collect();
    let mut complete = interfaces.iter().all(|i| i.config.is_ok());
    let rows: Vec<(docs::Entry, Vec<String>)> = docs::entries(configs.iter().copied(), &resources)
        .into_iter()
        .map(|e| {
            let missing = schema.missing(e.level, &e.custom);
            (e, missing)
        })
        .filter(|(_, missing)| !only_missing || !missing.is_empty())
        .collect();
    complete &= rows.iter().all(|(_, missing)| missing.is_empty());
    if json {
        let out: Vec<_> = rows
            .iter()
            .map(|(e, missing)| serde_json::json!({"level": e.level, "name": e.name, "custom": e.custom, "missing": missing}))
            .collect();
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(complete);
    }
    println!("environment: {env}");
    if schema.fields.is_empty() {
        println!("no fields are declared (docs-schema.yaml)");
        return Ok(complete);
    }
    // Only entries with fields at their level are printed; the limit counts those.
    let printed: Vec<_> = rows.iter().filter(|(e, _)| schema.for_level(e.level).next().is_some()).collect();
    for (n, (entry, missing)) in printed.iter().enumerate() {
        if !limit.shows(n) {
            break;
        }
        let fields: Vec<_> = schema.for_level(entry.level).collect();
        println!("\n{} ({})", entry.name, entry.level.label());
        let width = fields.iter().map(|d| d.title().chars().count()).max().unwrap_or(0);
        for d in fields {
            let shown = match entry.custom.get(&d.key) {
                Some(v) if !docs::is_blank(v) => match v {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Array(a) => {
                        a.iter().map(|i| i.as_str().unwrap_or("?")).collect::<Vec<_>>().join(", ")
                    }
                    other => other.to_string(),
                },
                _ if missing.contains(&d.key) => "⚠ missing".into(),
                _ => "–".into(),
            };
            if !only_missing || missing.contains(&d.key) {
                println!("  {:<width$}  {shown}", d.title());
            }
        }
    }
    limit.more(printed.len(), "entries");
    if only_missing && rows.is_empty() {
        println!("every required field has a value");
    }
    Ok(complete)
}

/// `ductus ports`: listening ports and HTTP routes, outbound connections, and port conflicts
/// for one environment. Returns false on conflicts or interfaces that don't load.
pub fn ports(root: &Path, env: &str) -> Result<bool> {
    use ductus_core::ports;
    let environment = Environment::load(root, env)?;
    let interfaces = interface_dirs(root, &environment)?;
    println!("environment: {env}");
    let mut problems = 0;
    for i in &interfaces {
        if let Err(e) = &i.config {
            problems += 1;
            println!("✗ {}: not shown, its config doesn't load: {}", i.label(), first_line(&format!("{e:#}")));
        }
    }
    let configs: Vec<&InterfaceConfig> = interfaces.iter().filter_map(|i| i.config.as_ref().ok()).collect();

    let mut listening = ports::listeners(configs.iter().copied());
    // The engine's own REST API listens too (unless it's `off`).
    let settings = ductus_core::settings::Settings::load(root)?;
    let mut conflicts = Vec::new();
    if let Some((host, port)) = settings.api.address(None)? {
        if let Some(l) = listening.iter().find(|l| l.port == port) {
            conflicts.push(format!("port {port}: the REST API (`api.listen` in ductus.yaml) and `{}`", l.interface));
        }
        listening.push(ports::api_listener(&host, port, settings.api.tls.as_ref(), settings.api.allow.as_ref()));
        listening.sort();
    }
    println!("\nListening");
    if listening.is_empty() {
        println!("  (nothing: no MLLP or HTTP sources, and the REST API is off)");
    } else {
        table(
            &["PORT", "PROTOCOL", "HOST", "INTERFACE", "ROUTE", "TLS", "ALLOWED"],
            listening.into_iter().map(|l| {
                vec![
                    l.port.to_string(),
                    l.protocol.into(),
                    l.host,
                    l.interface,
                    l.route.unwrap_or_default(),
                    l.tls,
                    l.allow,
                ]
            }),
        );
    }

    let resources = match ductus_core::Resources::load(root, &environment) {
        Ok(r) => r,
        Err(e) => {
            problems += 1;
            println!("✗ resources: {e:#}");
            Default::default()
        }
    };
    let outbound = ports::outbound(configs.iter().copied(), &resources);
    println!("\nConnects to");
    if outbound.is_empty() {
        println!("  (nothing)");
    } else {
        table(
            &["HOST", "PORT", "PROTOCOL", "USED BY", "TLS"],
            outbound.into_iter().map(|o| vec![o.host, o.port.to_string(), o.protocol.into(), o.used_by, o.tls]),
        );
    }

    println!();
    conflicts.extend(ductus_core::config::check_endpoints(configs.iter().copied()).into_iter().map(|p| p.text));
    if conflicts.is_empty() {
        println!("✓ no port conflicts");
    }
    for c in &conflicts {
        problems += 1;
        println!("✗ {c}");
    }
    Ok(problems == 0)
}

/// Print rows as aligned columns, indented two spaces.
fn table(headers: &[&str], rows: impl IntoIterator<Item = Vec<String>>) {
    let rows: Vec<Vec<String>> = rows.into_iter().collect();
    let widths: Vec<usize> = (0..headers.len())
        .map(|i| rows.iter().map(|r| r[i].chars().count()).chain([headers[i].len()]).max().unwrap_or(0))
        .collect();
    let line = |cells: Vec<&str>| {
        let padded: Vec<String> = cells.iter().zip(&widths).map(|(c, w)| format!("{c:<w$}")).collect();
        println!("  {}", padded.join("  ").trim_end());
    };
    line(headers.to_vec());
    for r in &rows {
        line(r.iter().map(String::as_str).collect());
    }
}

pub enum SecretCommand {
    Init,
    Set { name: String, value: Option<String>, root: PathBuf, env: String },
    List { root: PathBuf, env: String },
}

pub fn secret(command: SecretCommand) -> Result<()> {
    use ductus_core::secrets::{KEY_VAR, SecretStore, generate_key};
    match command {
        SecretCommand::Init => {
            println!("{}", generate_key());
            eprintln!(
                "Set this as {KEY_VAR} wherever Ductus runs. Keep it out of Git; without it the secrets can't be read."
            );
        }
        SecretCommand::Set { name, value, root, env } => {
            let key = std::env::var(KEY_VAR)
                .with_context(|| format!("{KEY_VAR} is not set (create one with `ductus secret init`)"))?;
            let value = match value {
                Some(v) => v,
                None => {
                    use std::io::{IsTerminal, Read};
                    let mut v = String::new();
                    // Typed: one line. Piped: everything, so multi-line values such as SSH
                    // private keys work (`ductus secret set KEY < id_ed25519`).
                    if std::io::stdin().is_terminal() {
                        std::io::stdin().read_line(&mut v)?;
                    } else {
                        std::io::stdin().read_to_string(&mut v)?;
                    }
                    v.trim_end_matches(['\r', '\n']).to_string()
                }
            };
            SecretStore::set(&root, &env, &name, &value, &key)?;
            println!("saved {name} in secrets/{env}.json");
        }
        SecretCommand::List { root, env } => match SecretStore::open(&root, &env)? {
            Some(store) => store.names().for_each(|n| println!("{n}")),
            None => println!("no secrets for {env}"),
        },
    }
    Ok(())
}

fn indent(text: &str, n: usize) -> String {
    let pad = " ".repeat(n);
    text.lines().map(|l| format!("{pad}{l}")).collect::<Vec<_>>().join("\n")
}

/// Load an interface's code the way the engine does: every function its destinations name
/// must be exported by its file (the destination's own, or the interface's), and every key
/// function its keys name (`{ script: key.ts }`) by its.
async fn load_functions(config: &ductus_core::InterfaceConfig) -> Result<()> {
    let functions = config.functions();
    let keys = config.key_functions();
    if functions.iter().all(Option::is_none) && keys.is_empty() {
        return Ok(()); // a `script:` no destination runs: nothing the engine loads
    }
    let mut isolate = Isolate::host();
    isolate.capture_console(); // top-level `console` lines: never among validate's output
    if functions.iter().any(Option::is_some) {
        isolate.add_functions(&ductus_script::Function::all(&functions), config.timeout).await?;
    }
    if !keys.is_empty() {
        isolate.add_keys(&keys.iter().map(ductus_script::Function::of).collect::<Vec<_>>()).await?;
    }
    Ok(())
}

pub(crate) fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ductus_core::ldap::{LdapAttributes, LdapAuth};

    #[test]
    fn validate_warns_when_renamed_and_reused_names_cant_be_told_apart() {
        let auth = |filter: &str, attributes: LdapAttributes| LdapAuth {
            resource: "corp".into(),
            user_base: "dc=h".into(),
            user_filter: filter.into(),
            attributes,
            groups: Default::default(),
            nested: false,
            group_base: None,
            refresh: std::time::Duration::from_secs(900),
        };
        assert!(directory_warnings(&auth("(uid={username})", LdapAttributes::default())).is_empty());
        let none = LdapAttributes { id: "none".into(), ..Default::default() };
        let w = directory_warnings(&auth("(uid={username})", none));
        assert!(w.len() == 1 && w[0].contains("gets a second account"), "{w:?}");
        let w = directory_warnings(&auth("(|(cn=*{username}*))", LdapAttributes::default()));
        assert!(w.len() == 1 && w[0].contains("set attributes.username"), "{w:?}");
        let named = LdapAttributes { username: Some("uid".into()), ..Default::default() };
        assert!(directory_warnings(&auth("(|(cn=*{username}*))", named)).is_empty());
    }
}
