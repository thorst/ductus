//! The public surface, frozen at 1.0 (`surface/` in the repository): every name someone's files,
//! scripts, dashboards or code can depend on, one per line, from the same sources as the reference
//! pages (the configuration files' JSON Schemas, the OpenAPI document, clap, the registries of
//! metrics, audit actions and codes) and the SDK's editor typings.
//!
//! A line is a name and what it is (`interface.yaml destination.mllp.timeout: duration`), so a
//! removal and a change of type both take a line away; `the_public_surface_only_grows` fails then.
//! Lines added are written into the list and pass: 1.x adds, only 2.0 removes. A value of a
//! choice has a line of its own (`... = strict`), so a new value is an addition too.
//! A type that takes more values than before (`yes/no` → `yes/no, or { payloads, index, rules }`)
//! keeps its line: every value it took still works.

#![cfg(test)]

use crate::reference::{branches, resolve};
use anyhow::Result;
use clap::CommandFactory;
use serde_json::Value;
use std::collections::BTreeSet;

/// The lists, by file name under `surface/`.
fn lists() -> Result<Vec<(&'static str, BTreeSet<String>)>> {
    Ok(vec![
        ("config.txt", config()?),
        ("api.txt", api()?),
        ("cli.txt", cli()),
        ("codes.txt", codes()),
        ("sdk.txt", sdk()?),
    ])
}

/// Every setting of every configuration file: its path, its type, and each value of a choice.
fn config() -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for s in &ductus_core::schema::SCHEMAS {
        let root: Value = serde_json::from_str(s.text)?;
        let file = s.files.first().copied().unwrap_or(s.name);
        settings(&root, &root, &format!("{file} "), &mut Vec::new(), &mut out);
    }
    Ok(out)
}

fn settings(root: &Value, node: &Value, path: &str, within: &mut Vec<String>, out: &mut BTreeSet<String>) {
    let (node, name) = resolve(root, node);
    // A definition that holds itself (a condition of conditions) is listed once.
    if let Some(name) = &name {
        if within.contains(name) {
            return;
        }
        within.push(name.clone());
    }
    let join = |key: &str| if path.ends_with(' ') { format!("{path}{key}") } else { format!("{path}.{key}") };
    if let Some(properties) = node["properties"].as_object() {
        for (key, value) in properties {
            let p = join(key);
            out.insert(format!("{p}: {}", kind(root, value)));
            for v in choices(root, value) {
                out.insert(format!("{p} = {v}"));
            }
            settings(root, value, &p, within, out);
        }
    }
    for branch in branches(node) {
        settings(root, branch, path, within, out);
    }
    if node["additionalProperties"].is_object() {
        settings(root, &node["additionalProperties"], &join("<name>"), within, out);
    }
    if node["items"].is_object() {
        settings(root, &node["items"], &format!("{}[]", path.trim_end()), within, out);
    }
    if name.is_some() {
        within.pop();
    }
}

/// A value's type in a word or two: `text`, `number`, `list of text`, `map of Retry`, `choice`.
fn kind(root: &Value, node: &Value) -> String {
    if let Some(t) = node["x-type"].as_str() {
        return t.to_string();
    }
    let (resolved, name) = resolve(root, node);
    if let Some(t) = resolved["x-type"].as_str() {
        return t.to_string();
    }
    if resolved["enum"].is_array() || resolved.get("const").is_some() {
        return "choice".into();
    }
    let alternatives = branches(resolved);
    if !alternatives.is_empty() {
        if alternatives.iter().all(|b| b.get("const").is_some() || b["enum"].is_array()) {
            return "choice".into();
        }
        if let Some(name) = name {
            return name;
        }
        let kinds: BTreeSet<String> = alternatives.iter().map(|b| kind(root, b)).collect();
        return kinds.into_iter().collect::<Vec<_>>().join(" or ");
    }
    let types: Vec<&str> = match &resolved["type"] {
        Value::String(t) => vec![t.as_str()],
        Value::Array(ts) => ts.iter().filter_map(Value::as_str).filter(|t| *t != "null").collect(),
        _ => vec![],
    };
    match types.as_slice() {
        ["array"] => format!("list of {}", kind(root, &resolved["items"])),
        ["object"] if resolved["additionalProperties"].is_object() => {
            format!("map of {}", kind(root, &resolved["additionalProperties"]))
        }
        ["object"] => name.unwrap_or_else(|| "object".into()),
        ["string"] => "text".into(),
        ["integer"] | ["number"] => "number".into(),
        ["boolean"] => "yes/no".into(),
        [] => name.unwrap_or_else(|| "any".into()),
        more => more.join(" or "),
    }
}

/// The values a choice takes.
fn choices(root: &Value, node: &Value) -> Vec<String> {
    let (node, _) = resolve(root, node);
    let text = |v: &Value| v.as_str().map_or(v.to_string(), str::to_string);
    let mut values: Vec<String> = node["enum"].as_array().into_iter().flatten().map(text).collect();
    values.extend(node.get("const").map(text));
    for b in branches(node) {
        values.extend(b["enum"].as_array().into_iter().flatten().map(text));
        values.extend(b.get("const").map(text));
    }
    values
}

/// Every operation (method, path, id), its parameters and answers, and every field of every
/// shape it sends or takes.
fn api() -> Result<BTreeSet<String>> {
    let doc = serde_json::to_value(ductus_runtime::api::openapi())?;
    let mut out = BTreeSet::new();
    for (path, operations) in doc["paths"].as_object().into_iter().flatten() {
        for (method, op) in operations.as_object().into_iter().flatten() {
            let Some(id) = op["operationId"].as_str() else { continue };
            out.insert(format!("{} {path} {id}", method.to_uppercase()));
            for p in op["parameters"].as_array().into_iter().flatten() {
                out.insert(format!(
                    "{id} {} {}: {}",
                    p["in"].as_str().unwrap_or("?"),
                    text(&p["name"]),
                    shape(&p["schema"])
                ));
            }
            for (media, body) in op["requestBody"]["content"].as_object().into_iter().flatten() {
                out.insert(format!("{id} takes {media}: {}", shape(&body["schema"])));
            }
            for (status, answer) in op["responses"].as_object().into_iter().flatten() {
                for (media, body) in answer["content"].as_object().into_iter().flatten() {
                    out.insert(format!("{id} answers {status} {media}: {}", shape(&body["schema"])));
                }
            }
        }
    }
    for (name, schema) in doc["components"]["schemas"].as_object().into_iter().flatten() {
        fields(name, schema, &mut out);
    }
    Ok(out)
}

fn fields(name: &str, schema: &Value, out: &mut BTreeSet<String>) {
    for (key, value) in schema["properties"].as_object().into_iter().flatten() {
        out.insert(format!("{name}.{key}: {}", shape(value)));
        for v in value["enum"].as_array().into_iter().flatten() {
            out.insert(format!("{name}.{key} = {}", text(v)));
        }
    }
    for v in schema["enum"].as_array().into_iter().flatten() {
        out.insert(format!("{name} = {}", text(v)));
    }
    for branch in ["oneOf", "anyOf", "allOf"].iter().filter_map(|k| schema[*k].as_array()).flatten() {
        fields(name, branch, out);
    }
}

fn text(v: &Value) -> String {
    v.as_str().map_or(v.to_string(), str::to_string)
}

/// An OpenAPI schema's type: a shape's name, `list of X`, `text`, `integer`.
fn shape(s: &Value) -> String {
    if let Some(r) = s["$ref"].as_str() {
        return r.rsplit('/').next().unwrap_or(r).to_string();
    }
    for k in ["oneOf", "anyOf", "allOf"] {
        if let Some(all) = s[k].as_array() {
            let kinds: BTreeSet<String> = all.iter().filter(|b| b["type"] != "null").map(shape).collect();
            return kinds.into_iter().collect::<Vec<_>>().join(" or ");
        }
    }
    if s["enum"].is_array() {
        return "choice".into();
    }
    let types: Vec<&str> = match &s["type"] {
        Value::String(t) => vec![t.as_str()],
        Value::Array(ts) => ts.iter().filter_map(Value::as_str).filter(|t| *t != "null").collect(),
        _ => vec![],
    };
    match types.as_slice() {
        ["array"] => format!("list of {}", shape(&s["items"])),
        ["object"] if s["additionalProperties"].is_object() => format!("map of {}", shape(&s["additionalProperties"])),
        ["string"] => "text".into(),
        [] => "any".into(),
        more => more.join(" or "),
    }
}

/// Every command, option (with its value's name), short form, environment variable and value of
/// a choice.
fn cli() -> BTreeSet<String> {
    let mut root = crate::Cli::command();
    root.build();
    let mut out = BTreeSet::new();
    command(&root, "ductus", true, &mut out);
    out
}

fn command(c: &clap::Command, path: &str, root: bool, out: &mut BTreeSet<String>) {
    out.insert(path.to_string());
    for arg in c.get_arguments().filter(|a| !a.is_hide_set() && (root || !a.is_global_set())) {
        if matches!(arg.get_id().as_str(), "help" | "version") {
            continue;
        }
        let values =
            arg.get_value_names().map(|v| v.iter().map(|n| format!(" <{n}>")).collect::<String>()).unwrap_or_default();
        let takes = arg.get_num_args().is_some_and(|n| n.takes_values());
        let name = match arg.get_long() {
            Some(long) => format!("--{long}{}", if takes { values.as_str() } else { "" }),
            None => values.trim().to_string(),
        };
        out.insert(format!("{path} {name}"));
        if let Some(short) = arg.get_short() {
            out.insert(format!("{path} -{short} = {}", name.split(' ').next().unwrap_or_default()));
        }
        if let Some(env) = arg.get_env() {
            out.insert(format!("{path} {} from {}", name.split(' ').next().unwrap_or_default(), env.to_string_lossy()));
        }
        for v in arg.get_possible_values().iter().filter(|v| !v.is_hide_set()) {
            out.insert(format!("{path} {} = {}", name.split(' ').next().unwrap_or_default(), v.get_name()));
        }
    }
    for sub in c.get_subcommands().filter(|s| !s.is_hide_set() && s.get_name() != "help") {
        command(sub, &format!("{path} {}", sub.get_name()), false, out);
    }
}

/// Metrics (with their type and labels), audit actions, `validate` and `doctor` codes, Event Log
/// IDs.
fn codes() -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for m in ductus_runtime::api::METRICS {
        out.insert(format!("metric {}: {}", m.name, m.kind));
        for label in m.labels.split(", ").filter(|l| !l.is_empty()) {
            out.insert(format!("metric {} label {label}", m.name));
        }
    }
    for (action, _) in ductus_store::AUDIT_ACTIONS {
        out.insert(format!("audit {action}"));
    }
    for c in crate::findings::CODES {
        out.insert(format!("validate {}", c.code));
    }
    for c in ductus_runtime::pg_settings::CODES {
        out.insert(format!("doctor {}", c.code));
    }
    for (id, level, _) in crate::service::messages::ABOUT {
        out.insert(format!("event log {id}: {level}"));
    }
    out
}

/// The SDK's declarations, as the editor sees them (`ductus types`): each line that declares
/// something, under the declaration that holds it (`PID > get 3(): CX;`). Comments aren't
/// surface.
fn sdk() -> Result<BTreeSet<String>> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let typings = rt.block_on(ductus_script::Isolate::generate_types())?;
    let mut out = BTreeSet::new();
    let mut within: Vec<String> = Vec::new();
    let mut comment = false;
    for line in typings.lines().map(str::trim) {
        if comment || line.starts_with("/*") {
            comment = !line.contains("*/");
            continue;
        }
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        if line.starts_with('}') {
            within.pop();
            if line == "}" || line == "};" {
                continue;
            }
        }
        let held = within.join(" > ");
        out.insert(if held.is_empty() { line.to_string() } else { format!("{held} > {line}") });
        if line.ends_with('{') {
            // The declaration's name: `export interface PID extends Segment {` is PID.
            let words: Vec<&str> = line.trim_end_matches('{').split_whitespace().collect();
            let name = match words.iter().position(|w| {
                matches!(*w, "interface" | "class" | "type" | "namespace" | "module" | "enum" | "function" | "const")
            }) {
                Some(i) => words.get(i + 1).copied().unwrap_or("?"),
                None => words.first().copied().unwrap_or("?"),
            };
            within.push(name.trim_end_matches(':').trim_matches('"').split('<').next().unwrap_or(name).to_string());
        }
    }
    Ok(out)
}

const HEADER: &str = "# The public surface frozen at 1.0: one name per line (see surface/README.md).
# Written by the test `the_public_surface_only_grows`; a line may be added, never removed in 1.x.
";

/// `name: T` is still there as `name: T, or …` (or `name: T or …`): its type took more values,
/// and every value it took still works (`archive: yes/no` became `yes/no, or { payloads, index,
/// rules }` in 1.3.3).
fn widened(line: &str, current: &BTreeSet<String>) -> bool {
    current
        .iter()
        .any(|now| now.strip_prefix(line).is_some_and(|rest| rest.starts_with(", or ") || rest.starts_with(" or ")))
}

#[test]
fn widened_types_still_count_as_there() {
    let current: BTreeSet<String> = ["a: yes/no, or { payloads }".to_string(), "b: text".to_string()].into();
    assert!(widened("a: yes/no", &current));
    assert!(!widened("b: number", &current));
    assert!(!widened("a: yes", &current), "a prefix of the type isn't the type");
}

#[test]
fn the_public_surface_only_grows() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../surface");
    let accept = std::env::var_os("DUCTUS_SURFACE_BREAK").is_some();
    let mut broken = Vec::new();
    for (file, current) in lists().unwrap() {
        let path = dir.join(file);
        let frozen: BTreeSet<String> = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_string)
            .collect();
        let gone: Vec<&String> = frozen.difference(&current).filter(|line| !widened(line, &current)).collect();
        if !gone.is_empty() && !accept {
            broken.push(format!(
                "surface/{file}: {} gone or changed:\n  {}",
                gone.len(),
                gone.iter().take(40).map(|s| s.as_str()).collect::<Vec<_>>().join("\n  ")
            ));
            continue;
        }
        if current != frozen {
            let text: String = current.iter().map(|l| format!("{l}\n")).collect();
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, format!("{HEADER}{text}")).unwrap();
        }
    }
    assert!(
        broken.is_empty(),
        "{}\n\nA 1.x release keeps every public name and its type (docs/upgrade.md, its versions section): put the \
         name back, or add the new one beside it. Only for 2.0, rerun with DUCTUS_SURFACE_BREAK=1 to \
         rewrite the lists.",
        broken.join("\n\n")
    );
}
