//! What a project's code uses, found without running it: the `db("...")`/`api("...")` calls
//! each interface's script reaches (through its imports, shared libraries included). Used by
//! `ductus validate`, `impact` and `doctor`, and by the REST API's reports.

use anyhow::{Context, Result};
use ductus_core::InterfaceConfig;
use ductus_core::assets::{Code, Export};
use ductus_core::find::{self, Group};
use ductus_core::impact::CodeUses;
use ductus_core::project_files::{DOCS_SCHEMA, ProjectFiles, RESOURCES, SETTINGS, environment_file, secrets_file};
use ductus_core::resources::Kind;
use ductus_core::secrets::SecretStore;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// Where `ductus types` writes the SDK's typings, relative to the project.
pub const TYPES_FILE: &str = ".ductus/types/ductus-sdk.d.ts";

/// Every file under `dir` (recursively) accepted by `keep`, skipping hidden folders and node_modules.
pub fn files_under(dir: &Path, keep: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if !name.starts_with('.') && name != "node_modules" {
                out.extend(files_under(&path, keep));
            }
        } else if keep(&path) {
            out.push(path);
        }
    }
    out.sort();
    out
}

pub fn is_ts(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == "ts") && !p.to_string_lossy().ends_with(".d.ts")
}

/// Forward-slash absolute path, the form the type checker uses; `..` worked out, as an interface
/// whose `script:` is `../../lib/adt.ts` names the same file as an import of it.
pub fn key(path: &Path) -> String {
    let text = path.to_string_lossy();
    let path = Path::new(plain(&text).as_ref()).to_path_buf();
    let mut whole = PathBuf::new();
    for part in std::path::absolute(&path).unwrap_or_else(|_| path.clone()).components() {
        match part {
            std::path::Component::ParentDir => _ = whole.pop(),
            part => whole.push(part),
        }
    }
    whole.to_string_lossy().replace('\\', "/")
}

/// A Windows path without the `\\?\` that `canonicalize` puts before it. Left on, Windows takes the
/// `/` and `..` after it as they are, and imports, resolved on the text, no longer find their file
/// (1.4.4 on Windows: `ductus release check` found shared code used by no interface).
fn plain(path: &str) -> std::borrow::Cow<'_, str> {
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{share}").into();
    }
    path.strip_prefix(r"\\?\").unwrap_or(path).into()
}

/// Add every .ts file in the project to `files`, so imports of shared libraries resolve, and
/// return the shared modules: files outside every interface folder (`interface_dirs`), one
/// instance per isolate, imported by many interfaces.
pub fn project_files(
    root: &Path,
    interface_dirs: &[&Path],
    files: &mut BTreeMap<String, String>,
) -> Result<Vec<String>> {
    let interface_dirs: Vec<String> = interface_dirs.iter().map(|d| format!("{}/", key(d))).collect();
    let mut shared = Vec::new();
    for f in files_under(root, &is_ts) {
        let k = key(&f);
        if !interface_dirs.iter().any(|d| k.starts_with(d)) {
            shared.push(k.clone());
        }
        files.insert(k, std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?);
    }
    Ok(shared)
}

/// The `db()`/`api()` calls reachable from an interface's code (its script and each
/// destination's, through their imports): one per resource, as `references_from` gives them.
pub fn code_references<'a>(
    config: &InterfaceConfig,
    analysis: &'a ductus_script::Analysis,
) -> Vec<&'a ductus_script::ResourceReference> {
    let mut out: Vec<&ductus_script::ResourceReference> =
        config.modules().iter().flat_map(|m| analysis.references_from(&key(m))).collect();
    out.sort_by(|a, b| (&a.kind, &a.name).cmp(&(&b.kind, &b.name)));
    out.dedup_by(|a, b| (&a.kind, &a.name) == (&b.kind, &b.name));
    out
}

/// The resource kind an SDK function names (`db` → database, `api` → API).
pub fn resource_kind(function: &str) -> Option<Kind> {
    match function {
        "db" => Some(Kind::Database),
        "api" => Some(Kind::Api),
        _ => None,
    }
}

/// What a project's code uses: the databases and APIs by interface, and the shared files.
#[derive(Debug, Clone, Default)]
pub struct ProjectCode {
    pub uses: CodeUses,
    /// The same uses with where each is written, and who loads which shared file (`ductus assets`).
    pub assets: Code,
}

/// The databases and APIs each interface's code uses ([`project_code`]'s).
pub fn code_uses(root: &Path, interface_dirs: &[&Path], configs: &[&InterfaceConfig]) -> Result<CodeUses> {
    Ok(project_code(root, interface_dirs, configs)?.uses)
}

/// `file` (its path in the project at `root`) is under a folder that is a project of its own: one
/// with `interfaces/` or a `ductus.yaml`. `known` keeps the answer for each folder looked at.
fn in_other_project(root: &Path, file: &str, known: &mut HashMap<String, bool>) -> bool {
    file.match_indices('/').any(|(end, _)| {
        let folder = &file[..end];
        *known.entry(folder.to_string()).or_insert_with(|| {
            let folder = root.join(folder);
            folder.join("interfaces").is_dir() || folder.join("ductus.yaml").is_file()
        })
    })
}

/// What each interface's code uses. Parsing and name resolution in Rust only (no
/// type checker, no V8), so it's quick. `interface_dirs` are every interface folder, loaded or not
/// (a file inside one is that interface's, not a shared library).
pub fn project_code(root: &Path, interface_dirs: &[&Path], configs: &[&InterfaceConfig]) -> Result<ProjectCode> {
    let mut files = BTreeMap::new();
    let shared = project_files(root, interface_dirs, &mut files)?;
    let analysis = ductus_script::analyze_syntax(&files, &shared, false);
    let base = format!("{}/", key(root));
    let relative = |file: &str| file.strip_prefix(&base).unwrap_or(file).to_string();
    let shared: BTreeSet<&str> = shared.iter().map(String::as_str).filter(|f| !f.ends_with(".test.ts")).collect();
    let mut out = ProjectCode::default();
    // Every shared file is listed, those nothing loads too, but not another project's inside this
    // folder (stored releases, an example): those count only when an interface here loads them.
    let mut projects = HashMap::new();
    let ours = shared.iter().filter(|f| !in_other_project(root, &relative(f), &mut projects));
    out.assets.shared = ours.map(|f| (relative(f), BTreeMap::new())).collect();
    let mut exports: HashMap<&str, Vec<Export>> = HashMap::new();
    for e in analysis.shared_exports.iter().filter(|e| shared.contains(e.module.as_str())) {
        exports.entry(&e.module).or_default().push(Export {
            name: e.name.clone(),
            line: e.line,
            deprecated: e.deprecated.clone(),
            shape: e.shape.clone(),
            inside: e.inside,
            ..Export::default()
        });
    }
    let mut uses_in: HashMap<&str, Vec<&ductus_script::ExportUse>> = HashMap::new();
    for u in &analysis.export_uses {
        uses_in.entry(&u.file).or_default().push(u);
    }
    // `name` of the file `module`, or every one for `*`.
    let mut used = |module: &str, name: &str, by: &mut dyn FnMut(&mut Export)| {
        let of = exports.get_mut(module).into_iter().flatten();
        of.filter(|e| name == "*" || e.name == name).for_each(by);
    };
    let mut reached: BTreeSet<String> = BTreeSet::new();
    for c in configs {
        let references: Vec<_> = code_references(c, &analysis)
            .into_iter()
            .filter_map(|r| {
                Some((resource_kind(&r.kind)?, r.name.clone(), format!("{}:{}", relative(&r.file), r.line)))
            })
            .collect();
        out.uses.insert(c.name.clone(), references.iter().map(|(kind, name, _)| (*kind, name.clone())).collect());
        out.assets.references.insert(c.name.clone(), references);

        let modules: Vec<String> = c.modules().iter().map(|m| key(m)).collect();
        let loaded: BTreeSet<&str> = modules.iter().flat_map(|m| analysis.loads(m)).collect();
        for file in loaded.iter().filter(|f| shared.contains(*f)) {
            // The interface's own code imports it (or it is the script itself), or another shared file does.
            let importers: Vec<&str> = loaded
                .iter()
                .copied()
                .filter(|l| analysis.imports.get(*l).is_some_and(|i| i.iter().any(|i| i == file)))
                .collect();
            let own = modules.iter().any(|m| m == file) || importers.iter().any(|i| !shared.contains(i));
            let through = if own { None } else { importers.first().map(|i| relative(i)) };
            out.assets.shared.entry(relative(file)).or_default().insert(c.name.clone(), through);
        }
        for file in &loaded {
            // A shared file that only exports a name again isn't a use of it, unless it's the
            // interface's script: the engine calls what that exports.
            let script = modules.iter().any(|m| m == file);
            for u in uses_in.get(file).into_iter().flatten() {
                if !u.passed_on || script || !shared.contains(file) {
                    used(&u.module, &u.name, &mut |e| _ = e.users.insert(c.name.clone()));
                }
            }
            if script {
                used(file, "*", &mut |e| _ = e.users.insert(c.name.clone()));
            }
        }
        for file in loaded.iter().filter(|f| uses_in.contains_key(*f)) {
            if !reached.contains(*file) {
                reached.insert(file.to_string());
            }
        }
    }
    for u in analysis.export_uses.iter().filter(|u| !u.passed_on && !reached.contains(u.file.as_str())) {
        let file = relative(&u.file);
        if !in_other_project(root, &file, &mut projects) {
            used(&u.module, &u.name, &mut |e| _ = e.others.insert(file.clone()));
        }
    }
    let exports = exports.into_iter().map(|(file, list)| (relative(file), list));
    out.assets.exports = exports.filter(|(file, _)| out.assets.shared.contains_key(file)).collect();
    Ok(out)
}

/// An interface whose files are searched: its name and its folder.
pub struct SearchedInterface<'a> {
    pub name: &'a str,
    pub dir: &'a Path,
}

/// What the project's files say about `words` (`ductus find`, `GET /find`): variables and secrets by
/// name, settings and code by line; then the files that couldn't be searched. `files` are the
/// project's own; `shared` the shared code's paths in it ([`project_code`]'s). Fixtures and tests
/// aren't read: they hold messages.
pub fn find_in_files(
    words: &find::Words,
    root: &Path,
    files: &ProjectFiles,
    interfaces: &[SearchedInterface],
    shared: &[String],
) -> (Vec<find::Hit>, Vec<String>) {
    let (mut hits, mut skipped) = (Vec::new(), Vec::new());
    let env = &files.environment;
    for (group, path) in [(Group::Variable, environment_file(env)), (Group::Secret, secrets_file(env))] {
        let Some(text) = files.text(&path) else { continue };
        let names: Result<Vec<String>> = match group {
            Group::Variable => ductus_core::env::read_file(text).map(|(all, _)| all.into_keys().collect()),
            _ => SecretStore::from_text(root, env, text).map(|s| s.names().map(str::to_string).collect()),
        };
        match names {
            Ok(names) => hits.extend(find::named_in(words, group, &path, text, &names)),
            Err(_) => skipped.push(path),
        }
    }
    let mut searched = Vec::new();
    for path in [SETTINGS, RESOURCES, DOCS_SCHEMA] {
        if let Some(text) = files.text(path) {
            searched.push(find::File { path: path.into(), text: text.into(), interface: None, settings: true });
        }
    }
    let mut read =
        |path: String, file: &Path, interface: Option<&str>, settings: bool| match std::fs::read_to_string(file) {
            Ok(text) => searched.push(find::File { path, text, interface: interface.map(Into::into), settings }),
            Err(_) => skipped.push(path),
        };
    for i in interfaces {
        // By its folder's name, wherever that is: a deploy in place runs each interface from the
        // release that brought it.
        let folder = i.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let config = i.dir.join("interface.yaml");
        read(format!("interfaces/{folder}/interface.yaml"), &config, Some(i.name), true);
        for file in files_under(i.dir, &|p| is_ts(p) && !p.to_string_lossy().ends_with(".test.ts")) {
            let inside = file.strip_prefix(i.dir).unwrap_or(&file).to_string_lossy().replace('\\', "/");
            read(format!("interfaces/{folder}/{inside}"), &file, Some(i.name), false);
        }
    }
    for path in shared {
        read(path.clone(), &root.join(path), None, false);
    }
    let (lines, unread) = find::in_files(words, &searched);
    hits.extend(lines);
    skipped.extend(unread);
    (hits, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_the_same_file_with_and_without_windows_long_prefix() {
        assert_eq!(plain(r"\\?\C:\p\lib\x.ts"), r"C:\p\lib\x.ts");
        assert_eq!(plain(r"\\?\UNC\nas\share\x.ts"), r"\\nas\share\x.ts");
        assert_eq!(plain("/p/lib/x.ts"), "/p/lib/x.ts");
        if cfg!(windows) {
            assert_eq!(key(Path::new(r"\\?\C:\p\interfaces/a\../../lib/x.ts")), "C:/p/lib/x.ts");
        } else {
            assert_eq!(key(Path::new("/p/interfaces/a/../../lib/x.ts")), "/p/lib/x.ts");
        }
    }
}
