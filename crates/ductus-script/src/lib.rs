//! Embedded V8 runtime for interface logic written in TypeScript.
//!
//! Interface code is real ES modules: `export function transform(msg)` in a `.ts`
//! file, free to import its own sibling modules and `@ductus/sdk`. One isolate can
//! host many interfaces; they share the SDK and the global scope.
//!
//! Every call into JavaScript has a time budget and every isolate a heap limit (`guard.rs`):
//! a runaway interface is stopped with a [`Runaway`] error instead of stalling the thread.

mod analysis;
pub mod errors;
mod guard;
mod heap;
mod inspect;
mod loader;
mod ops;
pub mod tsc;

pub use analysis::{
    Analysis, ConsoleCall, Diagnostic, Export, ExportUse, ResourceReference, SharedExport, Wait, analyze_syntax,
};
pub use guard::{Cause, DebugSwitch};
pub use heap::{GcKind, Heap, HeapWatch};
pub use inspect::{FromIsolate, InspectorSessions, ToIsolate};
pub use ops::{BoxFuture, FetchRequest, FetchResponse, KILL, Keep, QUARANTINE, Services, TRANSIENT};

use anyhow::{Context, Result, anyhow, bail};
use deno_core::error::JsError;
use deno_core::{JsRuntime, ModuleId, ModuleSpecifier, PollEventLoopOptions, RuntimeOptions, v8};
use guard::{Guard, Trip};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

/// Time budget for interfaces loaded without one, for tests and for loading modules.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
/// Heap limit for isolates created without one.
pub const DEFAULT_HEAP_MB: usize = 512;
/// How long a key function (`add_keys`) may run on one message before it's stopped. A key is read
/// while the sender waits for its ACK, on one thread for every interface's key functions, so a
/// loop must be stopped soon; a real key takes microseconds (measured: history.md 0.7.7.3), and
/// this leaves room for a garbage collection's pause and the first call's compile. The watchdog
/// checks every 10 ms, so a runaway is stopped between 50 and 60 ms.
pub const KEY_TIMEOUT: Duration = Duration::from_millis(50);

/// Interface code that was stopped: it ran past its time budget without pausing, or the
/// isolate's heap filled up while it ran. The isolate stays usable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Runaway {
    /// The interface whose code was running. `None` when it couldn't be told: code in a
    /// shared module, resumed after an `await`, has no interface's file on its stack.
    pub interface: Option<InterfaceId>,
    pub cause: Cause,
}

impl std::fmt::Display for Runaway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.cause {
            Cause::Timeout(budget) => {
                write!(f, "stopped: the script ran longer than its {budget:?} timeout without pausing (endless loop?)")
            }
            Cause::Heap(mb) => write!(f, "stopped: the script used up the {mb} MB script heap"),
        }
    }
}

impl std::error::Error for Runaway {}

/// Top-level code (or what it awaited) ran away while a module loaded (`Isolate::add_functions`).
/// Like any runaway in the event loop, V8 then dropped every queued continuation on the isolate:
/// an engine loading code into a live isolate must give up on the calls in flight there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadRanAway(pub Runaway);

impl std::fmt::Display for LoadRanAway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "loading the module: {}", self.0)
    }
}

impl std::error::Error for LoadRanAway {}

/// What `Isolate::tests_inspected` calls with the isolate before any code loads.
pub type BeforeLoading<'a> = &'a mut dyn FnMut(&mut Isolate) -> Result<()>;

/// Test files that didn't load (`Isolate::tests`), with what they wrote to `console` until then.
#[derive(Debug)]
pub struct TestsFailed {
    pub error: anyhow::Error,
    pub output: String,
}

impl std::fmt::Display for TestsFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.error)
    }
}

impl std::error::Error for TestsFailed {}

/// An async transform still running: resolves once the event loop settles its promise.
/// The isolate isn't borrowed while waiting, so other interfaces on the thread keep running.
pub struct PendingCall(Pin<Box<dyn Future<Output = CallResult>>>);

/// What a `PendingCall` resolves to; pass it to `Isolate::settle`.
pub type CallResult = Result<v8::Global<v8::Value>, Box<JsError>>;

impl Future for PendingCall {
    type Output = CallResult;
    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        self.0.as_mut().poll(cx)
    }
}

/// Result of starting a transform.
pub enum Call {
    /// Finished synchronously: the outgoing message, or None if filtered.
    Done(Option<String>),
    /// Async transform: await it (while something drives the event loop), then `settle`.
    Pending(PendingCall),
}

enum RawResult {
    Value(Option<String>),
    Promise(v8::Global<v8::Value>),
}

pub use loader::{normalize, transpile};

/// A project file an interface's code loaded, as its code version counts it (`Isolate::code_files`).
#[derive(Debug, Clone)]
pub struct CodeFile {
    /// Canonical, as the module was loaded.
    pub path: std::path::PathBuf,
    /// SHA-256 of `text`.
    pub hash: [u8; 32],
    /// Its text, normalized (`normalize`: no byte order mark, `\n` line ends).
    pub text: String,
    /// The project files it imports, in `path`'s form: which files each destination's code loads
    /// (history by destination, 0.7.4.2) follows them.
    pub imports: Vec<std::path::PathBuf>,
}

/// Name of the global function the test and typegen glue modules install.
const ENTRY: &str = "__ductus_entry";

/// deno_core leaves its own globals for the embedder to take away. Through them interface code
/// reached every native operation, not only the engine's services: one that aborts the process
/// (`op_panic`), one that imports past the loader's project rule, stdout (0.9.8, F34).
const CLOSE: &str = "delete globalThis.Deno; delete globalThis.__bootstrap;";

/// Formats for interfaces loaded without a config: HL7 in, HL7 out.
pub const DEFAULT_FORMATS: &str = r#"{"input":{"kind":"hl7"},"output":{"kind":"hl7"}}"#;

/// Handle to an interface loaded into an [`Isolate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InterfaceId(usize);

/// Handle to one of an interface's functions (e.g. one per destination), see `add_functions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FunctionId(usize);

/// One function of an interface to load (`Isolate::add_functions`): the file exporting it, its
/// name, and its formats as JSON (`InterfaceConfig::format_spec`).
#[derive(Debug, Clone, Copy)]
pub struct Function<'a> {
    pub module: &'a Path,
    pub name: &'a str,
    pub formats: &'a str,
}

impl<'a> Function<'a> {
    /// From the config's form (`InterfaceConfig::functions`).
    pub fn of(f: &'a ductus_core::config::Function) -> Self {
        Self { module: &f.module, name: &f.name, formats: &f.formats }
    }

    /// Each of `functions`, borrowed (`InterfaceConfig::functions`).
    pub fn all(functions: &'a [Option<ductus_core::config::Function>]) -> Vec<Option<Self>> {
        functions.iter().map(|f| f.as_ref().map(Self::of)).collect()
    }
}

/// A callable entry point and the interface it belongs to.
struct Entry {
    function: v8::Global<v8::Function>,
    interface: InterfaceId,
}

/// One V8 isolate hosting one or more interfaces (or a test suite).
pub struct Isolate {
    runtime: JsRuntime,
    /// Callable entry points, indexed by `FunctionId`.
    entries: Vec<Entry>,
    /// Each interface's first entry, indexed by `InterfaceId` (the guard's table is indexed the same).
    interfaces: Vec<FunctionId>,
    guard: Guard,
    /// Sets the pinned clock and the random seed (`pin_clock`), in a replay.
    clock: Option<v8::Global<v8::Function>>,
    /// V8's inspector is on (`with_inspector`).
    inspector: bool,
    /// What the module loader read (`code_files`).
    loaded: Rc<loader::Loaded>,
    /// The generation project files load as from now on (`set_generation`).
    generation: u64,
    /// What V8's GC callbacks write to (`heap_watch`). Last: dropped after `runtime`, whose
    /// isolate calls into it.
    gc: Box<heap::GcCallbacks>,
}

/// Replaces `Date` and `Math.random` so that a replay computes what the engine computed then, and
/// two versions replayed side by side compute alike: `new Date()` and `Date.now()` read a clock the
/// engine sets, `Math.random` is a seeded generator (mulberry32). `new Date(x)`, `Date.UTC`,
/// `Date.parse` and `instanceof Date` behave as before. Returns the setter `(ms, seed)`.
const PIN_CLOCK: &str = r#"(() => {
  const RealDate = Date;
  let now = 0, state = 0;
  function PinnedDate(...args) {
    if (!new.target) return new RealDate(now).toString();
    return args.length === 0 ? new RealDate(now) : new RealDate(...args);
  }
  Object.setPrototypeOf(PinnedDate, RealDate);
  PinnedDate.prototype = RealDate.prototype;
  PinnedDate.now = () => now;
  Object.defineProperty(globalThis, "Date", { value: PinnedDate, writable: true, configurable: true });
  Math.random = () => {
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), state | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  return (ms, seed) => { now = ms; state = seed | 0; };
})()"#;

/// The `Runaway` a guard trip stands for; `known` is the interface when the caller knows it.
fn runaway(known: Option<InterfaceId>, trip: Trip) -> Runaway {
    Runaway { interface: known.or(trip.interface.map(InterfaceId)), cause: trip.cause }
}

impl Isolate {
    /// An empty isolate without engine services. Must be created inside a tokio runtime.
    pub fn host() -> Self {
        Self::host_with(None)
    }

    /// An empty isolate whose interface code can use `services` (databases, env, secrets).
    pub fn host_with(services: Option<Rc<dyn Services>>) -> Self {
        Self::new(services, DEFAULT_HEAP_MB)
    }

    /// An empty isolate with engine services and a heap limit of `heap_mb`.
    pub fn new(services: Option<Rc<dyn Services>>, heap_mb: usize) -> Self {
        Self::with_inspector(services, heap_mb, false)
    }

    /// `new`, with V8's inspector on when `inspector`: debuggers can then attach through
    /// `inspector_sessions` (it costs nothing measurable while none is). Must be created inside a
    /// tokio runtime.
    pub fn with_inspector(services: Option<Rc<dyn Services>>, heap_mb: usize, inspector: bool) -> Self {
        let loader = loader::Loader::default();
        let loaded = loader.loaded.clone();
        let mut runtime = JsRuntime::new(RuntimeOptions {
            module_loader: Some(Rc::new(loader)),
            extensions: vec![ops::extension()],
            create_params: Some(v8::Isolate::create_params().heap_limits(0, heap_mb << 20)),
            inspector,
            is_main: inspector,
            ..Default::default()
        });
        // Before any interface code: `ops.js` and deno_core have taken what they need.
        runtime.execute_script("ductus:close", CLOSE).expect("deno_core's globals can be deleted");
        if let Some(services) = services {
            runtime.op_state().borrow_mut().put(services);
        }
        let context = runtime.main_context();
        let guard = Guard::new(runtime.v8_isolate(), context, heap_mb);
        runtime.add_near_heap_limit_callback(guard.heap_callback());
        let gc = heap::GcCallbacks::install(runtime.v8_isolate());
        Self {
            runtime,
            entries: Vec::new(),
            interfaces: Vec::new(),
            guard,
            clock: None,
            inspector,
            loaded,
            generation: 0,
            gc,
        }
    }

    /// This isolate's heap and garbage collections, as of its last collection: the reading other
    /// threads can take without waiting for this one (`HeapWatch::read`). It outlives the isolate
    /// (its numbers then stay as they were last).
    pub fn heap_watch(&self) -> std::sync::Arc<HeapWatch> {
        self.gc.watch()
    }

    /// The generation the next loads (`add_functions`, `code_files`) name project files by
    /// (`loader::generation_query`). V8 knows a module by its URL, so a file loaded again under the
    /// same one is the module it already has: in a project folder whose files changed on disk (a
    /// reload in folder mode) the changed code loads under a new generation and is read again,
    /// while code put back after a failed reload loads under its old one and gets its old modules,
    /// whatever the disk holds now. 0, a start's, adds nothing to the URLs.
    pub fn set_generation(&mut self, generation: u64) {
        self.generation = generation;
    }

    /// The project files the code of `modules` runs: each of them and everything they import,
    /// through shared files too (the SDK aside), once each, in path order, with each one's text
    /// as the loader read it. An `import("...")` that hasn't run yet is read from disk now. Call
    /// it after loading them (`add_functions`) and before `forget_code_files`.
    pub fn code_files(&self, modules: &[PathBuf]) -> Result<Vec<CodeFile>> {
        let mut todo = modules.iter().map(|m| Ok(self.module_specifier(m)?.to_string())).collect::<Result<Vec<_>>>()?;
        let mut seen = std::collections::BTreeSet::new();
        let mut files = Vec::new();
        while let Some(url) = todo.pop() {
            if !seen.insert(url.clone()) {
                continue;
            }
            let Some(found) = self.loaded.get(&url).or_else(|| loader::read(&url)) else { continue };
            todo.extend(found.imports.iter().cloned());
            let as_path = |url: &str| ModuleSpecifier::parse(url).ok().and_then(|u| u.to_file_path().ok());
            let path = as_path(&url).with_context(|| format!("not a file: {url}"))?;
            let imports = found.imports.iter().filter_map(|i| as_path(i)).collect();
            files.push(CodeFile { path, hash: found.hash, text: found.text, imports });
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    /// Let go of the loaded files' texts (once `code_files` has been asked for every interface):
    /// what's loaded later is recorded from then on.
    pub fn forget_code_files(&self) {
        self.loaded.clear();
    }

    /// The bytes of project files this isolate has read since it was made: each module once (V8
    /// keeps every module it loaded for the isolate's life, so the difference across a load is the
    /// code that load added).
    pub fn code_bytes_read(&self) -> u64 {
        self.loaded.read()
    }

    /// The bytes V8's heap holds once its garbage is collected. It collects everything first (a
    /// pause the size of the heap): for measurements and tests, never on a message's path.
    pub fn heap_used_collected(&mut self) -> usize {
        let isolate = self.runtime.v8_isolate();
        isolate.low_memory_notification();
        isolate.get_heap_statistics().used_heap_size()
    }

    /// A project module's URL at this isolate's generation (`set_generation`).
    fn module_specifier(&self, path: &Path) -> Result<ModuleSpecifier> {
        let mut url = file_url(path)?;
        url.set_query(loader::generation_query(self.generation).as_deref());
        Ok(url)
    }

    /// Where debuggers open sessions on this isolate; None without the inspector.
    pub fn inspector_sessions(&mut self) -> Option<InspectorSessions> {
        self.inspector.then(|| InspectorSessions(self.runtime.inspector().get_session_sender()))
    }

    /// Turns this isolate's time limit off while debuggers are attached.
    pub fn debug_switch(&self) -> DebugSwitch {
        self.guard.debug_switch()
    }

    /// Block this thread until a debugger has attached and said to go on
    /// (`Runtime.runIfWaitingForDebugger`, which VS Code and Chrome DevTools send once they've
    /// set their breakpoints). Call it before loading code, so top-level code stops at them too.
    pub fn wait_for_debugger(&mut self) {
        if self.inspector {
            self.runtime.inspector().wait_for_runtime_run_if_waiting_for_debugger();
        }
    }

    /// Interface code's `console` lines go to the engine's log from now on (target `script`),
    /// each with its place relative to `root`, those `levels` lets through (read for each line).
    pub fn console_to_log(&mut self, root: &Path, levels: std::sync::Arc<ductus_core::console::Consoles>) {
        let root = errors::Root::new(root);
        self.runtime.op_state().borrow_mut().put(ops::Console::Log { root, levels });
    }

    /// What the engine calls a loaded interface: the name its own `console` level is under
    /// (`Consoles::set`).
    pub fn name_interface(&mut self, interface: InterfaceId, name: &str) {
        let state = self.runtime.op_state();
        let mut state = state.borrow_mut();
        if !state.has::<ops::Names>() {
            state.put(ops::Names::default());
        }
        let names = &mut state.borrow_mut::<ops::Names>().0;
        if names.len() <= interface.0 {
            names.resize(interface.0 + 1, None);
        }
        names[interface.0] = Some(name.to_string());
    }

    /// Interface code's `console` lines are kept from now on, every level, until `take_console`.
    pub fn capture_console(&mut self) {
        self.runtime.op_state().borrow_mut().put(ops::Console::Captured(String::new()));
    }

    /// The `console` lines kept since the last call (`capture_console`), one per line.
    pub fn take_console(&mut self) -> String {
        match self.runtime.op_state().borrow_mut().try_borrow_mut::<ops::Console>() {
            Some(ops::Console::Captured(lines)) => std::mem::take(lines),
            _ => String::new(),
        }
    }

    /// For a replay: from now on the clock is the one `set_clock` sets (0 until then) and
    /// `Math.random` is seeded by it. Call it before loading interfaces, so their top-level code
    /// sees it too.
    pub fn pin_clock(&mut self) -> Result<()> {
        let setter =
            self.runtime.execute_script("ductus:pin-clock", PIN_CLOCK.to_string()).map_err(|e| anyhow!("{e}"))?;
        deno_core::scope!(scope, &mut self.runtime);
        let setter = v8::Local::new(scope, setter);
        let setter = v8::Local::<v8::Function>::try_from(setter).map_err(|_| anyhow!("the clock setter"))?;
        self.clock = Some(v8::Global::new(scope, setter));
        Ok(())
    }

    /// The time `new Date()` and `Date.now()` give (milliseconds since 1970), and the seed of
    /// `Math.random`'s sequence, until the next call (`pin_clock` first).
    pub fn set_clock(&mut self, now_ms: f64, seed: u32) -> Result<()> {
        let setter = self.clock.clone().context("the clock isn't pinned (pin_clock)")?;
        deno_core::scope!(scope, &mut self.runtime);
        let setter = v8::Local::new(scope, setter);
        let receiver = v8::undefined(scope).into();
        let args = [v8::Number::new(scope, now_ms).into(), v8::Integer::new_from_unsigned(scope, seed).into()];
        setter.call(scope, receiver, &args).context("setting the clock")?;
        Ok(())
    }

    /// An isolate with a single interface loaded; use `transform`.
    pub async fn interface(module: &Path) -> Result<Self> {
        let mut isolate = Self::host();
        isolate.add_interface(module).await?;
        Ok(isolate)
    }

    /// Load another HL7 interface module (which must export `transform(msg)`) into this isolate.
    pub async fn add_interface(&mut self, module: &Path) -> Result<InterfaceId> {
        self.add_interface_with(module, DEFAULT_FORMATS, DEFAULT_TIMEOUT).await
    }

    /// Load an interface module with its formats (`InterfaceConfig::format_spec`): how
    /// payloads are parsed for `transform`, and how its results are serialized. Each call of
    /// its code may run for `timeout` without pausing before it's stopped.
    pub async fn add_interface_with(
        &mut self,
        module: &Path,
        formats_json: &str,
        timeout: Duration,
    ) -> Result<InterfaceId> {
        let function = Function { module, name: "transform", formats: formats_json };
        Ok(self.add_functions(&[Some(function)], timeout).await?.0)
    }

    /// Load one interface's functions, each from its module with its formats
    /// (`InterfaceConfig::functions`): one per destination, None for a destination without code
    /// (its id is None too). Each module is loaded once: functions in one file share its
    /// module-level state, and files imported by several share theirs. Each call may run for
    /// `timeout` without pausing before it's stopped.
    pub async fn add_functions(
        &mut self,
        functions: &[Option<Function<'_>>],
        timeout: Duration,
    ) -> Result<(InterfaceId, Vec<Option<FunctionId>>)> {
        self.load_functions(functions, "__invoke", timeout, timeout).await
    }

    /// `add_functions`, each bound by the SDK's `__invokeTimed`: every call stamps when it starts,
    /// when the message is read, when the function's result is there and when that's serialized
    /// (`take_stamps`, after `time_stages`). For `ductus bench interface`; the engine's own
    /// functions are never bound so.
    pub async fn add_functions_timed(
        &mut self,
        functions: &[Option<Function<'_>>],
        timeout: Duration,
    ) -> Result<(InterfaceId, Vec<Option<FunctionId>>)> {
        self.load_functions(functions, "__invokeTimed", timeout, timeout).await
    }

    /// Keep the stamps of functions loaded with `add_functions_timed` from now on.
    pub fn time_stages(&mut self) {
        self.runtime.op_state().borrow_mut().put(ops::Stamps::default());
    }

    /// The stamps since the last take, in order: (stage, when), stage 0 a call's start, 1 its
    /// message read, 2 its function's result there, 3 that serialized.
    pub fn take_stamps(&mut self) -> Vec<(u32, std::time::Instant)> {
        match self.runtime.op_state().borrow_mut().try_borrow_mut::<ops::Stamps>() {
            Some(stamps) => std::mem::take(&mut stamps.0),
            None => Vec::new(),
        }
    }

    /// Load one interface's key functions (`InterfaceConfig::key_functions`): each takes the
    /// decoded message and answers its key, synchronously (`call_key`). Each call may run for
    /// [`KEY_TIMEOUT`]; the module's top-level code, for [`DEFAULT_TIMEOUT`].
    pub async fn add_keys(&mut self, functions: &[Function<'_>]) -> Result<(InterfaceId, Vec<FunctionId>)> {
        let functions: Vec<Option<Function>> = functions.iter().copied().map(Some).collect();
        let (interface, ids) = self.load_functions(&functions, "__key", DEFAULT_TIMEOUT, KEY_TIMEOUT).await?;
        Ok((interface, ids.into_iter().flatten().collect()))
    }

    /// Run a key function (`add_keys`) on a raw message: its key, "" for none. An error when it
    /// threw, answered something that isn't a key (a promise, an object), or ran away
    /// ([`Runaway`], within [`KEY_TIMEOUT`]).
    pub fn call_key(&mut self, function: FunctionId, raw: &str) -> Result<String> {
        match self.call(function, &[raw])? {
            RawResult::Value(key) => Ok(key.unwrap_or_default()),
            RawResult::Promise(_) => bail!("a key function answers at once; it can't wait for anything"),
        }
    }

    /// `add_functions` and `add_keys`: each function bound by the SDK's `wrapper` (`__invoke` or
    /// `__key`), the modules' top-level code given `load` to run, each call `timeout`.
    async fn load_functions(
        &mut self,
        functions: &[Option<Function<'_>>],
        wrapper: &str,
        load: Duration,
        timeout: Duration,
    ) -> Result<(InterfaceId, Vec<Option<FunctionId>>)> {
        let mut modules: Vec<&Path> = Vec::new();
        for f in functions.iter().flatten() {
            if !modules.contains(&f.module) {
                modules.push(f.module);
            }
        }
        let Some(first) = modules.first() else { bail!("no functions to load") };
        // The glue module sits beside the interface's first file, numbered by interface, so each
        // interface gets a unique one even when two start from the same file.
        let glue_url = file_url(&first.with_extension(format!("ts.__ductus__.{}.js", self.interfaces.len())))?;
        let quote = |s: &str| serde_json::to_string(s).expect("strings serialize");
        let mut urls = Vec::with_capacity(modules.len());
        let mut glue = String::new();
        for (i, module) in modules.iter().enumerate() {
            let url = self.module_specifier(module)?;
            glue.push_str(&format!("import * as entry{i} from \"{url}\";\n"));
            urls.push(url.to_string());
        }
        glue.push_str(&format!(
            r#"import {{ {wrapper} }} from "@ductus/sdk";
const bind = (entry, file, name, formats) => {{
  const f = entry[name];
  if (typeof f !== "function") throw new Error(`${{file}} must export a function named \`${{name}}\``);
  return (raw, meta) => {wrapper}(f, raw, formats, meta);
}};
"#
        ));
        for (i, f) in functions.iter().enumerate() {
            if let Some(f) = f {
                let entry = modules.iter().position(|m| *m == f.module).expect("listed above");
                glue.push_str(&format!(
                    "export const run{i} = bind(entry{entry}, {}, {}, {});\n",
                    quote(&f.module.display().to_string()),
                    quote(f.name),
                    f.formats
                ));
            }
        }
        let id = self.runtime.load_side_es_module_from_code(&glue_url, glue).await.map_err(|e| anyhow!("{e}"))?;
        self.evaluate(id, load).await?;

        let namespace = self.runtime.get_module_namespace(id).map_err(|e| anyhow!("{e}"))?;
        let interface = InterfaceId(self.interfaces.len());
        let mut ids = Vec::with_capacity(functions.len());
        for (i, f) in functions.iter().enumerate() {
            if f.is_none() {
                ids.push(None);
                continue;
            }
            let function = {
                deno_core::scope!(scope, &mut self.runtime);
                let namespace = v8::Local::new(scope, namespace.clone());
                let key = v8::String::new(scope, &format!("run{i}")).context("export name")?;
                let value = namespace.get(scope, key.into()).context("glue export")?;
                let function =
                    v8::Local::<v8::Function>::try_from(value).map_err(|_| anyhow!("glue export is not a function"))?;
                v8::Global::new(scope, function)
            };
            ids.push(Some(FunctionId(self.entries.len())));
            self.entries.push(Entry { function, interface });
        }
        let folder = file_url(first.parent().unwrap_or(Path::new(".")))?.to_string();
        let folder = if folder.ends_with('/') { folder } else { folder + "/" };
        self.guard.add(Some((urls, folder)), timeout);
        self.interfaces.push(ids.iter().flatten().copied().next().expect("at least one function"));
        Ok((interface, ids))
    }

    /// The interface a function belongs to.
    pub fn interface_of(&self, function: FunctionId) -> InterfaceId {
        self.entries[function.0].interface
    }

    /// Load test modules; `run_tests()` then executes everything they registered.
    /// `formats_json` is the interface's formats, used by the `input()` test helper. `console`
    /// lines are kept (`take_console`; the runner takes each test's own): what loading wrote is
    /// there first, or in the error when loading failed.
    pub async fn tests(modules: &[&Path], fixtures_json: &str, formats_json: &str) -> Result<Self, TestsFailed> {
        Self::tests_inspected(modules, fixtures_json, formats_json, None).await
    }

    /// `tests`, with the inspector on when `before_loading` is given: it's called with the isolate
    /// before any code loads (to offer it to debuggers and wait for one, `wait_for_debugger`).
    pub async fn tests_inspected(
        modules: &[&Path],
        fixtures_json: &str,
        formats_json: &str,
        before_loading: Option<BeforeLoading<'_>>,
    ) -> Result<Self, TestsFailed> {
        let mut isolate = Self::with_inspector(None, DEFAULT_HEAP_MB, before_loading.is_some());
        isolate.capture_console();
        let loaded = match before_loading {
            Some(before) => match before(&mut isolate) {
                Ok(()) => isolate.load_tests(modules, fixtures_json, formats_json).await,
                Err(e) => Err(e),
            },
            None => isolate.load_tests(modules, fixtures_json, formats_json).await,
        };
        match loaded {
            Ok(()) => Ok(isolate),
            Err(error) => Err(TestsFailed { error, output: isolate.take_console() }),
        }
    }

    async fn load_tests(&mut self, modules: &[&Path], fixtures_json: &str, formats_json: &str) -> Result<()> {
        let Some(first) = modules.first() else { bail!("no test files") };
        let mut imports = String::new();
        for m in modules {
            imports.push_str(&format!("import \"{}\";\n", file_url(m)?));
        }
        let glue = format!(
            r#"import {{ __setFixtures, __runTests }} from "@ductus/sdk";
__setFixtures({fixtures_json}, {formats_json});
{imports}globalThis.{ENTRY} = (options) => __runTests(options);
"#
        );
        self.load_main(first, glue).await
    }

    /// Contents of the editor typings for `@ductus/sdk` (`ductus-sdk.d.ts`).
    pub async fn generate_types() -> Result<String> {
        let glue = format!(
            "import {{ __generateTypes }} from \"@ductus/sdk\";\nglobalThis.{ENTRY} = () => __generateTypes();\n"
        );
        let mut isolate = Self::host();
        isolate.load_main(&std::env::current_dir()?.join("types"), glue).await?;
        isolate.run_tests().await.context("type generator returned nothing")
    }

    /// Load a main module that installs `globalThis.__ductus_entry`, and register it as entry 0.
    async fn load_main(&mut self, beside: &Path, glue: String) -> Result<()> {
        let dir = beside.parent().unwrap_or(Path::new("."));
        let specifier = file_url(&dir.join("__ductus_main__.js"))?;
        let id = self.runtime.load_main_es_module_from_code(&specifier, glue).await.map_err(|e| anyhow!("{e}"))?;
        self.evaluate(id, DEFAULT_TIMEOUT).await?;
        let function = {
            deno_core::scope!(scope, &mut self.runtime);
            let global = scope.get_current_context().global(scope);
            let key = v8::String::new(scope, ENTRY).context("entry name")?;
            let value = global.get(scope, key.into()).context("entry lookup")?;
            let function = v8::Local::<v8::Function>::try_from(value).map_err(|_| anyhow!("entry not installed"))?;
            v8::Global::new(scope, function)
        };
        self.guard.add(None, DEFAULT_TIMEOUT);
        let interface = InterfaceId(self.interfaces.len());
        self.interfaces.push(FunctionId(self.entries.len()));
        self.entries.push(Entry { function, interface });
        Ok(())
    }

    /// Run a module's top-level code (and anything it awaits) within `timeout`. Nothing
    /// else runs on the thread while interfaces load, so the budget is simply wall time.
    ///
    /// The event loop is driven only until this module has evaluated, not until it's idle: on a
    /// running thread (a deploy in place) other interfaces' calls may be in flight, and waiting
    /// for them would hold every interface on the thread for as long as the slowest call (and
    /// count it against this load's `timeout`). Their continuations that come due meanwhile run
    /// here; the rest go on once the thread's driver polls again.
    async fn evaluate(&mut self, id: ModuleId, timeout: Duration) -> Result<()> {
        self.guard.arm(timeout, false);
        let mut evaluated = std::pin::pin!(self.runtime.mod_evaluate(id));
        let runtime = &mut self.runtime;
        // The loop first, its error winning: a module that throws at its top level resolves
        // `evaluated` with Ok and reports the exception through the loop. The module's result
        // can also come a tick after the loop says it's idle: poll again then, and only after
        // many idle ticks in a row conclude that nothing will settle it.
        let mut idle = 0;
        let result = std::future::poll_fn(|cx| {
            let event_loop = runtime.poll_event_loop(cx, PollEventLoopOptions::default());
            if let Poll::Ready(Err(e)) = event_loop {
                return Poll::Ready(Err(anyhow!("{e}")));
            }
            if let Poll::Ready(done) = evaluated.as_mut().poll(cx) {
                // Its exception, if it threw, may surface on the loop's next turn.
                if done.is_ok()
                    && let Poll::Ready(Err(e)) = runtime.poll_event_loop(cx, PollEventLoopOptions::default())
                {
                    return Poll::Ready(Err(anyhow!("{e}")));
                }
                return Poll::Ready(done.map_err(|e| anyhow!("{e}")));
            }
            match event_loop {
                Poll::Pending => {
                    idle = 0;
                    Poll::Pending
                }
                Poll::Ready(Err(_)) => unreachable!("returned above"),
                Poll::Ready(Ok(())) if idle < 1_000 => {
                    idle += 1;
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
                Poll::Ready(Ok(())) => Poll::Ready(Err(anyhow!(
                    "its top-level code never finished: it awaits something nothing will settle"
                ))),
            }
        })
        .await;
        match self.guard.disarm(self.runtime.v8_isolate()) {
            Some(trip) => Err(LoadRanAway(Runaway { interface: None, cause: trip.cause }).into()),
            None => result,
        }
    }

    /// Run the (single) loaded interface's `transform` on a raw message (sync or async).
    pub async fn transform(&mut self, raw: &str) -> Result<Option<String>> {
        self.transform_with(InterfaceId(0), raw).await
    }

    /// Run a loaded interface's `transform`, driving the event loop itself until an async
    /// transform finishes. Use `begin`/`settle` instead when several interfaces share the isolate.
    /// Returns the outgoing message, or `None` when it was filtered out.
    pub async fn transform_with(&mut self, interface: InterfaceId, raw: &str) -> Result<Option<String>> {
        match self.begin(interface, raw)? {
            Call::Done(out) => Ok(out),
            Call::Pending(pending) => {
                let value = self.drive(pending).await?;
                Ok(self.output(value))
            }
        }
    }

    /// Run the event loop until `pending` settles.
    async fn drive(&mut self, mut pending: PendingCall) -> Result<v8::Global<v8::Value>> {
        std::future::poll_fn(|cx| {
            let event_loop = self.poll_event_loop(cx);
            if let Poll::Ready(Err(e)) = event_loop {
                return Poll::Ready(Err(e));
            }
            if let Poll::Ready(value) = Pin::new(&mut pending).poll(cx) {
                return Poll::Ready(value.map_err(|e| anyhow!("{e}")));
            }
            match event_loop {
                Poll::Pending => Poll::Pending,
                _ => Poll::Ready(Err(anyhow!(
                    "the transform's promise never settled: nothing is left for it to wait on"
                ))),
            }
        })
        .await
    }

    /// Run a function on a raw message with `meta` to completion, driving the event loop itself (one
    /// call at a time: a replay). Code that runs away is this call's, wherever it ran.
    pub async fn call_function(
        &mut self,
        function: FunctionId,
        raw: &str,
        meta: Option<&str>,
    ) -> Result<Option<String>> {
        let interface = self.interface_of(function);
        let finished = match self.begin_function(function, raw, meta)? {
            Call::Done(out) => return Ok(out),
            Call::Pending(pending) => self.drive(pending).await,
        };
        match finished {
            Ok(value) => Ok(self.output(value)),
            Err(e) => match e.downcast::<Runaway>() {
                Ok(runaway) => Err(Runaway { interface: runaway.interface.or(Some(interface)), ..runaway }.into()),
                Err(e) => Err(e),
            },
        }
    }

    /// Start an interface's (first) function on a raw message; see `begin_function`.
    pub fn begin(&mut self, interface: InterfaceId, raw: &str) -> Result<Call> {
        let function = *self.interfaces.get(interface.0).context("no such interface in this isolate")?;
        self.begin_function(function, raw, None)
    }

    /// Start a function on a raw message, with `meta` (JSON: message id etc.) as its second
    /// argument. Synchronous functions finish immediately; async ones return a `PendingCall`
    /// to await while the event loop is driven (see `poll_event_loop`).
    pub fn begin_function(&mut self, function: FunctionId, raw: &str, meta: Option<&str>) -> Result<Call> {
        let args: Vec<&str> = std::iter::once(raw).chain(meta).collect();
        match self.call(function, &args)? {
            RawResult::Value(out) => Ok(Call::Done(out)),
            RawResult::Promise(promise) => Ok(Call::Pending(PendingCall(Box::pin(self.runtime.resolve(promise))))),
        }
    }

    /// Turn a finished `PendingCall` into the outgoing message (or the transform's error).
    pub fn settle<E: std::fmt::Display>(&mut self, result: Result<v8::Global<v8::Value>, E>) -> Result<Option<String>> {
        let value = result.map_err(|e| anyhow!("{e}"))?;
        Ok(self.output(value))
    }

    /// The outgoing message a transform's result stands for (None: filtered).
    fn output(&mut self, value: v8::Global<v8::Value>) -> Option<String> {
        deno_core::scope!(scope, &mut self.runtime);
        let value = v8::Local::new(scope, value);
        if value.is_null_or_undefined() { None } else { Some(value.to_rust_string_lossy(scope)) }
    }

    /// Run the JavaScript event loop (pending database calls, timers...). Ready when idle.
    ///
    /// Code resumed after an `await` runs here. If it runs away, this returns a [`Runaway`]
    /// error. V8 then drops every queued continuation, not just the runaway's, so the
    /// async transforms in flight on this isolate will never settle: give up on all of them.
    pub fn poll_event_loop(&mut self, cx: &mut TaskContext<'_>) -> Poll<Result<()>> {
        self.guard.arm_any(DEFAULT_TIMEOUT); // continuations of any interface may run
        let poll = self.runtime.poll_event_loop(cx, PollEventLoopOptions::default());
        match self.guard.disarm(self.runtime.v8_isolate()) {
            Some(trip) => Poll::Ready(Err(runaway(None, trip).into())),
            None => poll.map_err(|e| anyhow!("{e}")),
        }
    }

    /// The time limit of each call into a loaded test suite (`ductus test --timeout`), for its
    /// synchronous part and for code it resumes after an `await` alike. Default
    /// [`DEFAULT_TIMEOUT`]; loading the test files keeps the default.
    pub fn set_tests_timeout(&mut self, timeout: Duration) {
        self.guard.set_timeout(0, timeout); // the suite's entry is the isolate's only one
    }

    /// Run the loaded test suite (tests may be async); returns the JSON report.
    pub async fn run_tests(&mut self) -> Result<String> {
        self.run_tests_with("{}").await
    }

    /// `run_tests` with the SDK runner's options (JSON): `filter` (tests whose name contains it),
    /// `list` (report the tests without running them).
    pub async fn run_tests_with(&mut self, options: &str) -> Result<String> {
        let report = match self.call(FunctionId(0), &[options])? {
            RawResult::Value(report) => report,
            RawResult::Promise(promise) => {
                let pending = PendingCall(Box::pin(self.runtime.resolve(promise)));
                let value = self.drive(pending).await?;
                self.output(value)
            }
        };
        report.context("test runner returned nothing")
    }

    /// Call an entry point within its interface's time budget.
    fn call(&mut self, entry: FunctionId, args: &[&str]) -> Result<RawResult> {
        let Entry { function, interface } = self.entries.get(entry.0).context("no such function in this isolate")?;
        let (function, interface) = (function.clone(), *interface);
        self.guard.arm_for(interface.0);
        let result = self.call_unguarded(function, args, interface);
        match self.guard.disarm(self.runtime.v8_isolate()) {
            Some(trip) => Err(runaway(Some(interface), trip).into()),
            None => result,
        }
    }

    fn call_unguarded(
        &mut self,
        function: v8::Global<v8::Function>,
        args: &[&str],
        interface: InterfaceId,
    ) -> Result<RawResult> {
        deno_core::scope!(scope, &mut self.runtime);
        v8::tc_scope!(let scope, scope);
        let function = v8::Local::new(scope, function);
        let args = args
            .iter()
            .map(|a| v8::String::new(scope, a).map(Into::into).context("argument"))
            .collect::<Result<Vec<v8::Local<v8::Value>>>>()?;
        let receiver = v8::undefined(scope);
        // Whose code this is, for what it does now and after every `await` (`ops::running`).
        let whose = v8::Integer::new_from_unsigned(scope, interface.0 as u32);
        scope.set_continuation_preserved_embedder_data(whose.into());
        let called = function.call(scope, receiver.into(), &args);
        let nobody = v8::undefined(scope);
        scope.set_continuation_preserved_embedder_data(nobody.into());
        match called {
            Some(result) if result.is_null_or_undefined() => Ok(RawResult::Value(None)),
            Some(result) if result.is_promise() => Ok(RawResult::Promise(v8::Global::new(scope, result))),
            Some(result) => Ok(RawResult::Value(Some(result.to_rust_string_lossy(scope)))),
            None => {
                let message = match scope.exception() {
                    Some(e) if e.is_object() => {
                        let obj = e.to_object(scope).context("exception")?;
                        let key = v8::String::new(scope, "stack").context("stack")?;
                        obj.get(scope, key.into())
                            .filter(|s| !s.is_undefined())
                            .unwrap_or(e)
                            .to_rust_string_lossy(scope)
                    }
                    Some(e) => e.to_rust_string_lossy(scope),
                    None => "script was terminated".to_string(),
                };
                Err(anyhow!(message))
            }
        }
    }
}

/// A module's `file://` URL as the isolate names it (in stack traces, and to debuggers).
pub fn module_url(path: &Path) -> Result<String> {
    Ok(file_url(path)?.to_string())
}

/// A path in the form `CodeFile::path` has: resolved as module URLs are, then back from the URL.
/// On Windows that drops `canonicalize`'s `\\?\` prefix, so a project folder given this way is a
/// prefix of its files' paths (with plain `canonicalize` it isn't: `\\?\C:\p` vs `C:\p\x.ts`).
pub fn loaded_path(path: &Path) -> Result<std::path::PathBuf> {
    file_url(path)?.to_file_path().map_err(|_| anyhow!("not a file path: {}", path.display()))
}

/// `file://` URL for a path, with `..` and symlinks resolved so specifiers always match.
/// The file itself may not exist yet (the in-memory glue module), but its folder must.
fn file_url(path: &Path) -> Result<ModuleSpecifier> {
    let resolve = || -> std::io::Result<std::path::PathBuf> {
        match std::fs::canonicalize(path) {
            Ok(p) => Ok(p),
            Err(_) => {
                let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
                let name = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
                Ok(std::fs::canonicalize(parent)?.join(name))
            }
        }
    };
    let absolute = resolve().with_context(|| format!("resolving {}", path.display()))?;
    ModuleSpecifier::from_file_path(&absolute).map_err(|_| anyhow!("not a valid path: {}", path.display()))
}
