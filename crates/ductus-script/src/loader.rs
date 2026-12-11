//! Module loading: local `.ts`/`.js` files plus the built-in `@ductus/sdk`.
//! Remote (http) imports are refused: interface code only runs what's in the project.
//!
//! Every project file loaded is also recorded (`Loaded`): its text as hashed and the project files
//! it imports. That's how the engine knows what each interface runs (its code version) without
//! reading or parsing anything a second time.

use anyhow::Context;
use deno_ast::swc::ast;
use deno_ast::swc::ecma_visit::{Visit, VisitWith};
use deno_core::error::ModuleLoaderError;
use deno_core::{
    ModuleLoadOptions, ModuleLoadReferrer, ModuleLoadResponse, ModuleLoader, ModuleSource, ModuleSourceCode,
    ModuleSpecifier, ModuleType, ResolutionKind, resolve_import,
};
use deno_error::JsErrorBox;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

const SDK_SPECIFIER: &str = "@ductus/sdk";
const SDK_URL: &str = "ductus:///sdk/index.ts";

/// The SDK's TypeScript sources, compiled into the binary.
const SDK_FILES: &[(&str, &str)] = &[
    ("/sdk/index.ts", include_str!("../../../sdk/src/index.ts")),
    ("/sdk/hl7.ts", include_str!("../../../sdk/src/hl7.ts")),
    ("/sdk/formats.ts", include_str!("../../../sdk/src/formats.ts")),
    ("/sdk/http.ts", include_str!("../../../sdk/src/http.ts")),
    ("/sdk/paths.ts", include_str!("../../../sdk/src/paths.ts")),
    ("/sdk/schema.ts", include_str!("../../../sdk/src/schema.ts")),
    ("/sdk/segments-v25.ts", include_str!("../../../sdk/src/segments-v25.ts")),
    ("/sdk/services.ts", include_str!("../../../sdk/src/services.ts")),
    ("/sdk/testing.ts", include_str!("../../../sdk/src/testing.ts")),
    ("/sdk/typegen.ts", include_str!("../../../sdk/src/typegen.ts")),
];

/// SDK files that are tables and nothing a debugger steps into or a stack trace points at (no
/// code), so they go to V8 with no source map. Every isolate holds each SDK file's JavaScript and
/// its inline map, and a map carries the whole TypeScript again: for the 40 KB of generated HL7
/// segments, 183 KB of every isolate's heap with the map, 100 KB without (1.0.1, measured with
/// `superseded_code_costs`'s first heap figure against the tables emptied; an isolate is ~2.1 MB).
const DATA_ONLY: &[&str] = &["/sdk/segments-v25.ts"];

/// `transpile`, without the source map (`DATA_ONLY`).
fn transpile_without_map(specifier: &ModuleSpecifier, ts: &str) -> anyhow::Result<String> {
    let emitted = parse(specifier, ts, deno_ast::MediaType::TypeScript)?
        .transpile(
            &deno_ast::TranspileOptions {
                imports_not_used_as_values: deno_ast::ImportsNotUsedAsValues::Remove,
                ..Default::default()
            },
            &Default::default(),
            &deno_ast::EmitOptions { source_map: deno_ast::SourceMapOption::None, ..Default::default() },
        )?
        .into_source();
    Ok(emitted.text)
}

/// Transpile TypeScript to JavaScript (type annotations stripped, no type check).
pub fn transpile(specifier: &ModuleSpecifier, ts: &str) -> anyhow::Result<String> {
    transpile_parsed(parse(specifier, ts, deno_ast::MediaType::TypeScript)?)
}

fn parse(
    specifier: &ModuleSpecifier,
    text: &str,
    media_type: deno_ast::MediaType,
) -> anyhow::Result<deno_ast::ParsedSource> {
    Ok(deno_ast::parse_module(deno_ast::ParseParams {
        specifier: specifier.clone(),
        // deno_ast wants the byte order mark gone (it would copy the text to drop it, and asserts
        // in debug builds); a file saved by a Windows editor may start with one.
        text: text.strip_prefix('\u{feff}').unwrap_or(text).into(),
        media_type,
        capture_tokens: false,
        scope_analysis: false,
        maybe_syntax: None,
    })?)
}

/// The first line of every transpiled module: a statement V8 can stop at, before any of the file's
/// own code. A debugger (VS Code's) sets a breakpoint at line 0, column 0 of each source-mapped
/// script, to bind the person's breakpoints before the code runs. In a module with no top-level code
/// (`export function transform…` alone, the usual route.ts), V8 moved that one into the first
/// function, onto the very place of the person's breakpoint, and reported only the debugger's as
/// hit: VS Code 1.149's debugger took the stop for its own and went on (0.8.10.5). Its own line, so
/// the source map moves down one line and every other column stays as emitted.
const PROLOGUE: &str = "globalThis;\n";

fn transpile_parsed(parsed: deno_ast::ParsedSource) -> anyhow::Result<String> {
    use base64::Engine;
    let emitted = parsed
        .transpile(
            &deno_ast::TranspileOptions {
                imports_not_used_as_values: deno_ast::ImportsNotUsedAsValues::Remove,
                ..Default::default()
            },
            &Default::default(),
            &deno_ast::EmitOptions { source_map: deno_ast::SourceMapOption::Separate, ..Default::default() },
        )?
        .into_source();
    let map = emitted.source_map.context("transpiling gave no source map")?;
    let mut map: serde_json::Value = serde_json::from_str(&map).context("reading the transpiled source map")?;
    // `;` starts the mappings with an empty line: the prologue's.
    match map.get_mut("mappings") {
        Some(serde_json::Value::String(mappings)) => mappings.insert(0, ';'),
        _ => anyhow::bail!("the transpiled source map has no mappings"),
    }
    let mut text = emitted.text;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let map = base64::engine::general_purpose::STANDARD.encode(map.to_string());
    Ok(format!("{PROLOGUE}{text}//# sourceMappingURL=data:application/json;base64,{map}"))
}

/// A file's text as its code version counts it: without a byte order mark, lines ending in `\n`,
/// so a Windows checkout (CRLF) and a Linux one of the same commit have the same version.
pub fn normalize(text: &str) -> String {
    text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n")
}

/// SHA-256 of a normalized text.
pub fn hash(normalized: &str) -> [u8; 32] {
    Sha256::digest(normalized.as_bytes()).into()
}

/// A project file the loader read.
#[derive(Debug, Clone)]
pub struct LoadedModule {
    /// Its text, normalized (`normalize`).
    pub text: String,
    /// `hash(text)`.
    pub hash: [u8; 32],
    /// The project files it imports (`file:` URLs): static imports, re-exports and `import("...")`
    /// of a literal, whether or not they've been loaded yet.
    pub imports: Vec<String>,
}

/// Every project file an isolate's loader read, by `file:` URL, and how many bytes of project
/// files it has read in all.
#[derive(Default)]
pub struct Loaded(RefCell<BTreeMap<String, LoadedModule>>, std::cell::Cell<u64>);

impl Loaded {
    pub fn get(&self, url: &str) -> Option<LoadedModule> {
        self.0.borrow().get(url).cloned()
    }

    /// Drop what's recorded (its texts): what's loaded later is recorded from then on. The bytes
    /// read in all (`read`) are kept.
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// The bytes of project files read since the isolate was made (each module once: a file V8
    /// already has is not read again).
    pub fn read(&self) -> u64 {
        self.1.get()
    }

    fn insert(&self, url: String, module: LoadedModule) {
        self.1.set(self.1.get() + module.text.len() as u64);
        self.0.borrow_mut().insert(url, module);
    }
}

#[derive(Default)]
pub struct Loader {
    pub loaded: Rc<Loaded>,
}

impl ModuleLoader for Loader {
    fn resolve(
        &self,
        specifier: &str,
        referrer: &str,
        _kind: ResolutionKind,
    ) -> Result<ModuleSpecifier, ModuleLoaderError> {
        if specifier == SDK_SPECIFIER {
            return ModuleSpecifier::parse(SDK_URL).map_err(JsErrorBox::from_err);
        }
        resolve(specifier, referrer)
    }

    fn load(
        &self,
        specifier: &ModuleSpecifier,
        _referrer: Option<&ModuleLoadReferrer>,
        _options: ModuleLoadOptions,
    ) -> ModuleLoadResponse {
        ModuleLoadResponse::Sync(load(specifier, &self.loaded))
    }
}

fn load(specifier: &ModuleSpecifier, loaded: &Loaded) -> Result<ModuleSource, ModuleLoaderError> {
    let code = match specifier.scheme() {
        "ductus" => {
            let index = SDK_FILES
                .iter()
                .position(|(path, _)| *path == specifier.path())
                .ok_or_else(|| JsErrorBox::generic(format!("no such SDK module: {specifier}")))?;
            sdk_javascript(index, specifier).map_err(generic)?
        }
        "file" => {
            let path =
                specifier.to_file_path().map_err(|_| JsErrorBox::generic(format!("bad file URL: {specifier}")))?;
            let text = std::fs::read_to_string(&path)
                .map_err(|e| JsErrorBox::generic(format!("cannot read {}: {e}", path.display())))?;
            let media_type = match path.extension().and_then(|e| e.to_str()) {
                Some("ts" | "mts") => deno_ast::MediaType::TypeScript,
                Some("js" | "mjs") => deno_ast::MediaType::JavaScript,
                _ => return Err(JsErrorBox::generic(format!("unsupported module type: {}", path.display()))),
            };
            // JavaScript goes to V8 as written (it reports its own syntax errors): parsed here only
            // for its imports.
            let parsed = parse(specifier, &text, media_type);
            let normalized = normalize(&text);
            let found = parsed.as_ref().map(|p| imports(p, specifier)).unwrap_or_default();
            let module = LoadedModule { hash: hash(&normalized), text: normalized, imports: found };
            loaded.insert(specifier.to_string(), module);
            match media_type {
                deno_ast::MediaType::TypeScript => transpile_parsed(parsed.map_err(generic)?).map_err(generic)?,
                _ => text,
            }
        }
        other => {
            return Err(JsErrorBox::generic(format!(
                "imports from `{other}:` are not allowed ({specifier}); interface code may only import project files and @ductus/sdk"
            )));
        }
    };
    Ok(ModuleSource::new(ModuleType::JavaScript, ModuleSourceCode::String(code.into()), specifier, None))
}

/// The SDK file `SDK_FILES[index]` as JavaScript: transpiled once per process, then shared by every
/// isolate. Each new isolate used to transpile the SDK again (~8 ms, a third of what `validate` and
/// `test` spent per interface, which make one isolate each).
fn sdk_javascript(index: usize, specifier: &ModuleSpecifier) -> anyhow::Result<String> {
    static JAVASCRIPT: [std::sync::OnceLock<String>; SDK_FILES.len()] =
        [const { std::sync::OnceLock::new() }; SDK_FILES.len()];
    if let Some(js) = JAVASCRIPT[index].get() {
        return Ok(js.clone());
    }
    // Two threads may both transpile the first time: the same text, one kept.
    let js = if DATA_ONLY.contains(&SDK_FILES[index].0) {
        transpile_without_map(specifier, SDK_FILES[index].1)?
    } else {
        transpile(specifier, SDK_FILES[index].1)?
    };
    Ok(JAVASCRIPT[index].get_or_init(|| js).clone())
}

/// The query a generation puts on a project file's URL (`?g=3`): a project folder's files loaded
/// again after they changed on disk (a reload, 0.7.5.3) are new modules to V8, which knows a module
/// by its URL. Generation 0 (a start) has none, so a start's URLs are the plain paths.
pub fn generation_query(generation: u64) -> Option<String> {
    (generation > 0).then(|| format!("g={generation}"))
}

/// `resolve_import`, keeping the referrer's generation on the project file it resolves to: what a
/// module of generation 3 imports is generation 3 too, so the whole graph loads again from disk.
/// The SDK (`ductus:`) has none: it never changes while the engine runs. A project file may only
/// import files of its own project (`outside_project`).
pub(crate) fn resolve(specifier: &str, referrer: &str) -> Result<ModuleSpecifier, JsErrorBox> {
    let mut url = resolve_import(specifier, referrer).map_err(JsErrorBox::from_err)?;
    if url.scheme() == "file"
        && let Ok(from) = ModuleSpecifier::parse(referrer)
        && from.scheme() == "file"
    {
        if let Some(why) = outside_project(&from, &url) {
            return Err(JsErrorBox::generic(why));
        }
        if url.query().is_none()
            && let Some(query) = from.query()
        {
            url.set_query(Some(query));
        }
    }
    Ok(url)
}

/// Why `to` can't be imported from `from`, when it's outside `from`'s project (0.9.3, the sandbox
/// review): a path, `..` or a symbolic link leading out of the project folder would run (and, in
/// a code version, store) a file of the server's that no one reviewed with the project. A
/// project is the nearest folder above `from` that holds an `interfaces` folder (its layout:
/// `<project>/interfaces/<name>/`); a file with none above it (a test's bare file) isn't held.
fn outside_project(from: &ModuleSpecifier, to: &ModuleSpecifier) -> Option<String> {
    let (from, to) = (from.to_file_path().ok()?, to.to_file_path().ok()?);
    let root = from.ancestors().skip(1).find(|dir| dir.join("interfaces").is_dir())?;
    let (root_real, to_real) = (real_path(root), real_path(&to));
    (!to_real.starts_with(&root_real)).then(|| {
        format!(
            "`{}` is outside the project folder ({}): interface code may only import the project's own files and @ductus/sdk",
            to.display(),
            root.display()
        )
    })
}

/// `path` with its symbolic links and `..` resolved, as far as it exists (a file not written yet
/// is its existing folder's real path and the rest).
fn real_path(path: &std::path::Path) -> std::path::PathBuf {
    let mut rest = Vec::new();
    let mut at = path;
    loop {
        if let Ok(real) = at.canonicalize() {
            let mut out = real;
            for part in rest.iter().rev() {
                match part {
                    std::path::Component::ParentDir => {
                        out.pop();
                    }
                    std::path::Component::Normal(p) => out.push(p),
                    _ => {}
                }
            }
            return out;
        }
        match (at.parent(), at.components().next_back()) {
            (Some(parent), Some(last)) => {
                rest.push(last);
                at = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// A project file the loader hasn't read (yet): an `import("...")` that hasn't run. None when it
/// can't be read (that import fails when it runs).
pub(crate) fn read(url: &str) -> Option<LoadedModule> {
    let specifier = ModuleSpecifier::parse(url).ok()?;
    let path = specifier.to_file_path().ok()?;
    let text = std::fs::read_to_string(&path).ok()?;
    let media_type = match path.extension().and_then(|e| e.to_str()) {
        Some("js" | "mjs") => deno_ast::MediaType::JavaScript,
        _ => deno_ast::MediaType::TypeScript,
    };
    let found = parse(&specifier, &text, media_type).map(|p| imports(&p, &specifier)).unwrap_or_default();
    let text = normalize(&text);
    Some(LoadedModule { hash: hash(&text), text, imports: found })
}

/// The project files a parsed module imports, as `file:` URLs (the SDK and anything that won't
/// resolve left out: loading refuses those anyway).
pub(crate) fn imports(parsed: &deno_ast::ParsedSource, referrer: &ModuleSpecifier) -> Vec<String> {
    let mut found = Specifiers::default();
    parsed.program_ref().visit_with(&mut found);
    let mut urls: Vec<String> = found
        .0
        .iter()
        .filter_map(|s| resolve(s, referrer.as_str()).ok())
        .filter(|url| url.scheme() == "file")
        .map(|url| url.to_string())
        .collect();
    urls.sort();
    urls.dedup();
    urls
}

/// Import specifiers written in a module: static imports, re-exports, `import("literal")`.
#[derive(Default)]
struct Specifiers(Vec<String>);

impl Visit for Specifiers {
    fn visit_import_decl(&mut self, n: &ast::ImportDecl) {
        self.0.push(n.src.value.to_string_lossy().to_string());
    }

    fn visit_export_all(&mut self, n: &ast::ExportAll) {
        self.0.push(n.src.value.to_string_lossy().to_string());
    }

    fn visit_named_export(&mut self, n: &ast::NamedExport) {
        if let Some(src) = &n.src {
            self.0.push(src.value.to_string_lossy().to_string());
        }
    }

    fn visit_call_expr(&mut self, n: &ast::CallExpr) {
        if matches!(n.callee, ast::Callee::Import(_))
            && let Some(first) = n.args.first()
            && let ast::Expr::Lit(ast::Lit::Str(s)) = &*first.expr
        {
            self.0.push(s.value.to_string_lossy().to_string());
        }
        n.visit_children_with(self);
    }
}

fn generic(e: anyhow::Error) -> JsErrorBox {
    JsErrorBox::generic(format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.9.3: a project file imports its project's files (shared code too), and nothing outside
    /// the project folder: not by `..`, an absolute path or a symbolic link.
    #[test]
    fn imports_stay_inside_the_project_folder() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        for d in ["interfaces/adt", "shared"] {
            std::fs::create_dir_all(project.join(d)).unwrap();
        }
        std::fs::create_dir_all(dir.path().join("elsewhere")).unwrap();
        for f in ["project/interfaces/adt/transform.ts", "project/shared/names.ts", "elsewhere/x.ts"] {
            std::fs::write(dir.path().join(f), "export const x = 1;\n").unwrap();
        }
        let from = ModuleSpecifier::from_file_path(project.join("interfaces/adt/transform.ts")).unwrap();
        let shared = resolve("../../shared/names.ts", from.as_str()).unwrap();
        resolve("./names.ts", shared.as_str()).expect("shared code imports shared code");
        resolve("../../shared/not-written-yet.ts", from.as_str()).expect("a missing file fails when loaded, not here");

        let outside = dir.path().join("elsewhere/x.ts");
        for specifier in
            ["../../../elsewhere/x.ts".to_string(), ModuleSpecifier::from_file_path(&outside).unwrap().to_string()]
        {
            let err = resolve(&specifier, from.as_str()).unwrap_err().to_string();
            assert!(err.contains("outside the project folder"), "{specifier}: {err}");
        }
        let err = resolve("../../../elsewhere/x.ts", shared.as_str()).unwrap_err().to_string();
        assert!(err.contains("outside the project folder"), "from shared code too: {err}");

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, project.join("shared/link.ts")).unwrap();
            let err = resolve("../../shared/link.ts", from.as_str()).unwrap_err().to_string();
            assert!(err.contains("outside the project folder"), "a link out: {err}");
        }

        // A bare file with no project above it (tests) isn't held.
        let bare = ModuleSpecifier::from_file_path(dir.path().join("elsewhere/y.ts")).unwrap();
        resolve("../project/shared/names.ts", bare.as_str()).unwrap();
    }

    #[test]
    fn the_sdk_is_transpiled_once_and_as_before() {
        for (index, (path, source)) in SDK_FILES.iter().enumerate() {
            let specifier = ModuleSpecifier::parse(&format!("ductus://{path}")).unwrap();
            let first = sdk_javascript(index, &specifier).unwrap();
            if DATA_ONLY.contains(path) {
                assert!(!first.contains("sourceMappingURL"), "{path}: a table, no source map");
                assert!(!first.contains(": Record<"), "{path}: transpiled");
            } else {
                assert_eq!(first, transpile(&specifier, source).unwrap(), "{path}: what transpiling gives");
            }
            // From a thread of its own (isolates on other threads share it): the same text.
            let again = std::thread::spawn(move || sdk_javascript(index, &specifier).unwrap()).join().unwrap();
            assert_eq!(again, first, "{path}");
        }
    }

    /// The prologue is the first line, and the source map still takes each line of the emitted
    /// code back to its line and column in the TypeScript.
    #[test]
    fn a_transpiled_module_starts_with_the_prologue_and_maps_back() {
        use base64::Engine;
        let specifier = ModuleSpecifier::parse("file:///p/interfaces/a/route.ts").unwrap();
        let ts = "import type { Message } from \"@ductus/sdk\";\n\nexport function transform(msg: Message) {\n  msg.set(\"MSH-5\", \"LAB\");\n  return msg;\n}\n";
        let js = transpile(&specifier, ts).unwrap();
        let lines: Vec<&str> = js.lines().collect();
        assert_eq!(format!("{}\n", lines[0]), PROLOGUE, "{js}");
        let (row, col) = (2, lines[2].find("msg.set").expect("msg.set on line 2"));
        let url = lines.last().unwrap().strip_prefix("//# sourceMappingURL=data:application/json;base64,").unwrap();
        let map = base64::engine::general_purpose::STANDARD.decode(url).unwrap();
        let map = deno_ast::swc::sourcemap::SourceMap::from_slice(&map).unwrap();
        let token = map.lookup_token(row as u32, col as u32).unwrap();
        assert_eq!((token.get_src_line(), token.get_src_col()), (3, 2), "msg.set at route.ts:4:3\n{js}");
        assert!(map.lookup_token(0, 0).is_none_or(|t| t.get_dst_line() != 0), "the prologue maps to nothing");
    }
}
