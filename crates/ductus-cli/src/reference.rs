//! `ductus reference DOCS` (hidden): the docs site's reference pages, made from the binary itself
//! so they can't drift from it: the command line (clap), the REST API (the OpenAPI document), the
//! configuration files (their JSON Schemas, `ductus_core::schema`), `validate`'s finding codes
//! (`findings::CODES`), Event Log IDs, Prometheus metrics and audit actions. It also rewrites the reference part of `DOCS/SUMMARY.md`.
//!
//! The pages are committed; a CLI test writes them into a temporary folder and compares, so a
//! change to a command, an API operation or a setting fails until `ductus reference docs` is run.

use anyhow::{Context, Result, bail};
use clap::CommandFactory;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

/// One page: where under `reference/`, its title in the book's contents, how deep it sits there.
struct Page {
    path: String,
    title: String,
    depth: usize,
    text: String,
}

impl Page {
    fn new(path: &str, title: &str, depth: usize, text: String) -> Self {
        Self { path: path.into(), title: title.into(), depth, text }
    }
}

const BEGIN: &str = "<!-- reference: written by `ductus reference docs`; edit the sources, not this list -->";
const END: &str = "<!-- end of reference -->";

/// The folders under `reference/` this command owns: emptied and written again each time.
const OWNED: [&str; 3] = ["cli", "api", "config"];

pub fn write(docs: &Path) -> Result<()> {
    let pages = pages()?;
    let dir = docs.join("reference");
    // Emptied, not removed: Windows refuses to remove a folder some program has open (a shell
    // standing in it, an editor's watcher), even when it's empty.
    for owned in OWNED.map(|o| dir.join(o)) {
        let Ok(entries) = std::fs::read_dir(&owned) else { continue };
        for entry in entries {
            let path = entry.with_context(|| format!("reading {}", owned.display()))?.path();
            let gone = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            gone.with_context(|| format!("emptying {}", owned.display()))?;
        }
    }
    for page in &pages {
        let file = dir.join(&page.path);
        std::fs::create_dir_all(file.parent().expect("a folder"))
            .with_context(|| format!("creating {}", file.display()))?;
        std::fs::write(&file, &page.text).with_context(|| format!("writing {}", file.display()))?;
    }
    let summary = docs.join("SUMMARY.md");
    if summary.is_file() {
        let text = std::fs::read_to_string(&summary).with_context(|| format!("reading {}", summary.display()))?;
        let (Some(start), Some(end)) = (text.find(BEGIN), text.find(END)) else {
            bail!("{} has no reference block (`{BEGIN}` … `{END}`)", summary.display());
        };
        let mut contents = String::new();
        for page in &pages {
            let _ = writeln!(contents, "{}- [{}](reference/{})", "  ".repeat(page.depth), page.title, page.path);
        }
        let _ = writeln!(contents, "  - [Libraries and versions](reference/libraries.md)");
        let _ = writeln!(contents, "  - [The archive's format](reference/archive.md)");
        let updated = format!("{}{BEGIN}\n{contents}{}", &text[..start], &text[end..]);
        std::fs::write(&summary, updated).with_context(|| format!("writing {}", summary.display()))?;
    }
    let index = docs.join("nuances/index.md");
    if index.is_file() {
        let text = std::fs::read_to_string(&index).with_context(|| format!("reading {}", index.display()))?;
        std::fs::write(&index, with_nuance_lists(&text, &nuance_lists(docs)?)?)
            .with_context(|| format!("writing {}", index.display()))?;
    }
    println!("wrote {} reference pages under {}", pages.len(), dir.display());
    Ok(())
}

const NUANCES_BEGIN: &str =
    "<!-- nuances: written by `ductus reference docs` from the pages; edit them, not these lists -->";
const NUANCES_END: &str = "<!-- end of nuances -->";

/// The nuances' index lists, by subject and by level: every page of `nuances/` in the book's
/// order (SUMMARY.md), every `## … (level N)` heading on them.
fn nuance_lists(docs: &Path) -> Result<String> {
    let summary = std::fs::read_to_string(docs.join("SUMMARY.md")).context("reading SUMMARY.md")?;
    let mut subjects = Vec::new(); // (title, page, [(level, heading)])
    for line in summary.lines().map(str::trim) {
        let Some((title, page)) = line
            .strip_prefix("- [")
            .and_then(|l| l.split_once("](nuances/"))
            .and_then(|(t, rest)| Some((t, rest.strip_suffix(".md)")?)))
        else {
            continue;
        };
        if page == "index" {
            continue;
        }
        let file = docs.join("nuances").join(format!("{page}.md"));
        let text = std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
        let mut entries = Vec::new();
        for heading in text.lines().filter_map(|l| l.strip_prefix("## ")) {
            let level = heading
                .strip_suffix(')')
                .and_then(|h| h.rsplit_once(" (level "))
                .and_then(|(_, n)| n.parse::<u8>().ok())
                .filter(|n| (1..=5).contains(n))
                .with_context(|| {
                    format!("{}: `{heading}` doesn't end with its level, `(level 1)` … `(level 5)`", file.display())
                })?;
            entries.push((level, heading.to_string()));
        }
        subjects.push((title.to_string(), page.to_string(), entries));
    }
    let mut out = String::from("## By subject\n\n");
    for (title, page, entries) in &subjects {
        let _ = writeln!(out, "- [{title}]({page}.md) ({})", entries.len());
    }
    const LEVELS: [&str; 5] = ["Foundations", "Practitioner", "Professional", "Advanced", "Expert"];
    for (n, name) in (1u8..).zip(LEVELS) {
        let these: Vec<_> = subjects
            .iter()
            .flat_map(|(title, page, entries)| entries.iter().map(move |(l, h)| (*l, h, title, page)))
            .filter(|(l, ..)| *l == n)
            .collect();
        let _ = writeln!(out, "\n## Level {n}: {name} ({})\n", these.len());
        for (_, heading, title, page) in these {
            let short = heading.rsplit_once(" (level ").map_or(heading.as_str(), |(h, _)| h);
            let _ = writeln!(out, "- [{short}]({page}.md#{}) ({title})", anchor(heading));
        }
    }
    Ok(out)
}

fn with_nuance_lists(index: &str, lists: &str) -> Result<String> {
    let (Some(start), Some(end)) = (index.find(NUANCES_BEGIN), index.find(NUANCES_END)) else {
        bail!("nuances/index.md has no lists block (`{NUANCES_BEGIN}` … `{NUANCES_END}`)");
    };
    Ok(format!("{}{NUANCES_BEGIN}\n{lists}{}", &index[..start], &index[end..]))
}

fn pages() -> Result<Vec<Page>> {
    let mut pages = vec![Page::new("index.md", "Reference", 0, index())];
    pages.extend(cli());
    pages.extend(api()?);
    pages.extend(config()?);
    pages.push(validate_codes());
    pages.push(doctor_codes());
    pages.push(event_log());
    pages.push(metrics());
    pages.push(audit());
    Ok(pages)
}

fn index() -> String {
    "# Reference

Everything Ductus takes and gives, listed: every command, API operation, setting, Event Log ID, \
metric and audit action. These pages are made from the engine itself (`ductus reference`), so \
they always match the version they come with. The guides explain how the pieces fit together; \
the [nuances](../nuances/index.md) say what could surprise you.

- [Command line](cli/index.md): every `ductus` command and option.
- [REST API](api/index.md): every operation under `/api/v1`, who may call it, and what it takes \
and returns.
- [Configuration files](config/index.md): every setting of `interface.yaml`, `resources.yaml`, \
`ductus.yaml`, the environment files and `docs-schema.yaml`.
- [Validate findings](validate.md): every code `ductus validate` reports, and what to do.
- [Doctor findings](doctor.md): what `ductus doctor` says about the database's settings.
- [Event Log IDs](event-log.md): what the Windows service writes to the Event Log.
- [Prometheus metrics](metrics.md): what `GET /api/v1/metrics` serves.
- [Audit actions](audit.md): what the audit log records.
- [Libraries and versions](libraries.md): what each build contains.
- [The archive's format](archive.md): how the archive keeps messages, to read it without Ductus.
"
    .into()
}

/// Lines joined into paragraphs (doc comments and clap's help wrap at 100 columns), lists and
/// code kept as they are.
fn paragraphs(text: &str) -> String {
    let mut out = String::new();
    let mut code = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        let fence = trimmed.starts_with("```");
        let block = trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with('|');
        if out.is_empty() {
            out.push_str(line.trim());
        } else if code || fence || block || line.trim().is_empty() || out.ends_with('\n') {
            out.push('\n');
            out.push_str(if code { line } else { line.trim_end() });
        } else {
            out.push(' ');
            out.push_str(trimmed);
        }
        if line.trim().is_empty() {
            out.push('\n');
        }
        if fence {
            code = !code;
        }
    }
    while out.contains("\n\n\n") {
        out = out.replace("\n\n\n", "\n\n");
    }
    out.trim().to_string()
}

/// Text for a table cell: one line, no `|`.
fn cell(text: &str) -> String {
    sentence(&paragraphs(text)).replace('|', "\\|").replace("\n\n", "<br><br>").replace('\n', "<br>")
}

/// Ends with a full stop (clap drops the one doc comments end with).
fn sentence(text: &str) -> String {
    let text = text.trim_end();
    if text.is_empty() || text.ends_with(['.', ':', '!', '?']) || text.ends_with("```") {
        text.to_string()
    } else {
        format!("{text}.")
    }
}

/// The id mdBook gives a heading, for links within a page.
fn anchor(heading: &str) -> String {
    heading
        .chars()
        .filter_map(|c| match c {
            c if c.is_alphanumeric() || c == '_' || c == '-' => Some(c.to_ascii_lowercase()),
            c if c.is_whitespace() => Some('-'),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// The command line

fn cli() -> Vec<Page> {
    let mut root = crate::Cli::command();
    root.build();
    let commands: Vec<&clap::Command> =
        root.get_subcommands().filter(|c| !c.is_hide_set() && c.get_name() != "help").collect();
    let mut list = String::new();
    for c in &commands {
        let about = c.get_about().map(|a| a.to_string()).unwrap_or_default();
        let first = paragraphs(&about).split(". ").next().unwrap_or_default().trim_end_matches('.').to_string();
        let _ = writeln!(list, "| [`ductus {}`]({}.md) | {} |", c.get_name(), c.get_name(), cell(&first));
    }
    let globals: Vec<&clap::Arg> = root.get_arguments().filter(|a| a.is_global_set() && !a.is_hide_set()).collect();
    let mut overview = format!(
        "# Command line

`ductus` is one program: the engine (`ductus run`), the tools around it (`validate`, `test`, \
`doctor`, `replay`), and the commands that talk to a running engine through its REST API \
(`status`, `drain`, `pause`; these need a token, `--token` or `DUCTUS_TOKEN`). Every command \
explains itself with `--help`; these pages say the same, with every option.

Options can also come from the environment (the variable each one names), or from a file of \
`NAME=value` lines given with `--env-file`, which the Linux packages and the Windows service use \
(`/etc/ductus/ductus.env`, `C:\\ProgramData\\Ductus\\ductus.env`).

| Command | What it does |
|---|---|
{list}"
    );
    if !globals.is_empty() {
        overview.push_str("\n## Options for every command\n\n");
        overview.push_str(&options_table(&globals));
    }
    let mut pages = vec![Page::new("cli/index.md", "Command line", 1, overview)];
    for c in commands {
        let mut text = String::new();
        command_text(&mut text, c, &format!("ductus {}", c.get_name()), 1);
        pages.push(Page::new(&format!("cli/{}.md", c.get_name()), &format!("ductus {}", c.get_name()), 2, text));
    }
    pages
}

fn command_text(out: &mut String, command: &clap::Command, path: &str, level: usize) {
    let _ = writeln!(out, "{} `{path}`\n", "#".repeat(level));
    let about = command.get_long_about().or(command.get_about()).map(|a| a.to_string()).unwrap_or_default();
    if !about.is_empty() {
        let _ = writeln!(out, "{}\n", sentence(&paragraphs(&about)));
    }
    let usage = command.clone().bin_name(path).render_usage().to_string();
    let usage = usage.trim_start_matches("Usage:").trim();
    let _ = writeln!(out, "```text\n{usage}\n```\n");
    let arguments: Vec<&clap::Arg> =
        command.get_arguments().filter(|a| !a.is_hide_set() && !a.is_global_set() && !builtin(a)).collect();
    let (positional, options): (Vec<&clap::Arg>, Vec<&clap::Arg>) =
        arguments.into_iter().partition(|a| a.is_positional());
    if !positional.is_empty() {
        let _ = writeln!(out, "**Arguments**\n\n{}", options_table(&positional));
    }
    if !options.is_empty() {
        let _ = writeln!(out, "**Options**\n\n{}", options_table(&options));
    }
    for sub in command.get_subcommands().filter(|c| !c.is_hide_set() && c.get_name() != "help") {
        command_text(out, sub, &format!("{path} {}", sub.get_name()), level + 1);
    }
}

/// clap's own `--help` and `--version`.
fn builtin(arg: &clap::Arg) -> bool {
    matches!(arg.get_id().as_str(), "help" | "version")
}

fn options_table(args: &[&clap::Arg]) -> String {
    let mut out = String::from("| | What it does | Default | Environment |\n|---|---|---|---|\n");
    for arg in args {
        let values = arg
            .get_value_names()
            .map(|v| v.iter().map(|n| format!("<{n}>")).collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        let takes_value = arg.get_num_args().is_some_and(|n| n.takes_values());
        let name = if arg.is_positional() {
            values
        } else {
            let mut names: Vec<String> = arg.get_short().map(|s| format!("-{s}")).into_iter().collect();
            names.extend(arg.get_long().map(|l| format!("--{l}")));
            let mut name = names.join(", ");
            if takes_value && !values.is_empty() {
                name = format!("{name} {values}");
            }
            name
        };
        let help = arg.get_long_help().or(arg.get_help()).map(|h| h.to_string()).unwrap_or_default();
        let default: Vec<String> = arg.get_default_values().iter().map(|v| v.to_string_lossy().into_owned()).collect();
        let default = default.join(", ");
        let default = if default.is_empty() || !takes_value { String::new() } else { format!("`{default}`") };
        let env = arg.get_env().map(|e| format!("`{}`", e.to_string_lossy())).unwrap_or_default();
        let _ = writeln!(out, "| `{name}` | {} | {default} | {env} |", cell(&help));
    }
    out
}

// ---------------------------------------------------------------------------------------------
// The REST API

fn api() -> Result<Vec<Page>> {
    let doc = serde_json::to_value(ductus_runtime::api::openapi())?;
    let tags: Vec<(String, String)> = doc["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| (t["name"].as_str().unwrap_or_default().into(), t["description"].as_str().unwrap_or_default().into()))
        .collect();
    let mut list = String::new();
    for (name, description) in &tags {
        let _ = writeln!(list, "| [{}]({name}.md) | {} |", title(name), cell(description));
    }
    let info = doc["info"]["description"].as_str().unwrap_or_default();
    let overview = format!(
        "# REST API

{}

The API is served by the engine at `/api/v1`, where `api.listen` in ductus.yaml says \
(`http://127.0.0.1:7700/api/v1` by default; HTTPS with `api.tls`). The web UI uses only this \
API, so anything it does, a script can do. The machine-readable description (OpenAPI 3.1) is at \
`/api/v1/openapi.json` on any engine, and `ductus api-spec` prints it without one.

**Who may call what.** Each operation says who may call it:

| | |
|---|---|
| public | anyone, without signing in (`/health`, for load balancers; signing in) |
| signed in | any person or token |
| a person | a person signed in with a password (their own account's settings) |
| operator | the operator or admin role: changes such as resend, pause, drain |
| admin | the admin role: accounts and tokens |
| audit | the `audit` permission (admins have it) |

A token acts with its own role, and a person's token never above that person. Reading a \
message's payload also needs the `payloads` permission, and is written in the audit log first.

**Errors** come back as JSON, `{{\"error\": \"what went wrong, in words\"}}`, every one of them, \
with the HTTP status saying what kind: 400 a request that can't be done as asked (or a body that \
isn't JSON), 401 not signed in, 403 not allowed, 404 nothing there, 405 a method the path doesn't \
take (`Allow` lists those it does), 409 not now (it changed meanwhile), 413 a body over the \
limit, 415 a body sent without `Content-Type: application/json`, 422 JSON of the wrong shape (the \
error names the field), 503 the engine can't do it now (the database is unreachable, or it \
couldn't write the audit row first). Before 1.0.1, the 405, 413, 415 and 422 answers, and a 400 \
for a body or query that couldn't be read, were plain text.

**Long lists come a page at a time**: interfaces, messages, the quarantine, the audit log, \
accounts, tokens, sessions, alerts, certificates, assets, owners, documentation, impact, ports, \
retention, hotspots, deployments, connection checks and what Find finds (with a `group`). Each takes `limit` (100 by default, at \
most 1,000; `0` for only the counts) and `before`, and answers with the page, `next_before` (pass \
it back as `before` for the next page; absent on the last) and counts over every item, whatever \
the page holds (`matched` for those the filters chose, `total` for all). Treat `next_before` as \
opaque: what it holds can change between versions. Most also take `q`: only those with every \
word of it, ignoring case. A list ordered by something that changes (interfaces worst first, \
hotspots most waiting first, alerts open first) can show an item twice or skip it once if it \
moves between two pages ([the nuance](../../nuances/monitoring.md#a-list-ordered-by-health-or-backlog-can-move-while-you-page-it-level-3)); \
`ductus status` and the other commands read every page for you.

| Part | What it covers |
|---|---|
{list}",
        paragraphs(info)
    );
    let mut pages = vec![Page::new("api/index.md", "REST API", 1, overview)];
    let schemas = &doc["components"]["schemas"];
    for (tag, description) in &tags {
        let mut text = format!("# {}\n\n{}.\n\n", title(tag), description.trim_end_matches('.'));
        let mut shapes = BTreeSet::new();
        for (path, item) in doc["paths"].as_object().into_iter().flatten() {
            for (method, op) in item.as_object().into_iter().flatten() {
                if op["tags"].as_array().is_some_and(|t| t.iter().any(|t| t == tag.as_str())) {
                    operation(&mut text, method, path, op, &mut shapes);
                }
            }
        }
        // The shapes used, and the ones they use.
        let mut todo: Vec<String> = shapes.iter().cloned().collect();
        while let Some(name) = todo.pop() {
            for used in schema_refs(&schemas[&name]) {
                if shapes.insert(used.clone()) {
                    todo.push(used);
                }
            }
        }
        if !shapes.is_empty() {
            text.push_str("## Shapes\n\nThe JSON bodies the operations above take and return.\n\n");
            for name in &shapes {
                shape(&mut text, name, &schemas[name]);
            }
        }
        pages.push(Page::new(&format!("api/{tag}.md"), &title(tag), 2, text));
    }
    Ok(pages)
}

fn title(tag: &str) -> String {
    match tag {
        "me" => "Your account".into(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

fn operation(out: &mut String, method: &str, path: &str, op: &Value, shapes: &mut BTreeSet<String>) {
    let method = method.to_uppercase();
    let _ = writeln!(out, "## `{method} /api/v1{path}`\n");
    let summary = op["summary"].as_str().or(op["description"].as_str()).unwrap_or_default();
    let _ = writeln!(out, "{}\n", paragraphs(summary));
    let access = ductus_runtime::api::ACCESS
        .iter()
        .find(|(m, p, _)| *m == method && *p == path)
        .map_or("signed", |(_, _, a)| *a);
    let who = match access {
        "public" => "anyone, without signing in",
        "signed" => "anyone signed in (a person or a token)",
        "user" => "a person signed in with a password",
        "operator" => "an operator or admin",
        "admin" => "an admin",
        "audit" => "anyone with the `audit` permission",
        "deploy" => "an operator or admin with the `deploy` permission (admins have it)",
        "download" => "anyone with the `download` permission, or an operator or admin with `deploy` (admins have both)",
        other => other,
    };
    let _ = writeln!(out, "**Who may call it:** {who}.\n");
    if let Some(params) = op["parameters"].as_array().filter(|p| !p.is_empty()) {
        out.push_str("**Parameters**\n\n| | In | Type | |\n|---|---|---|---|\n");
        for p in params {
            let required = if p["required"] == true { " (required)" } else { "" };
            let _ = writeln!(
                out,
                "| `{}`{required} | {} | {} | {} |",
                p["name"].as_str().unwrap_or_default(),
                p["in"].as_str().unwrap_or_default(),
                type_of(&p["schema"], shapes),
                cell(p["description"].as_str().unwrap_or_default())
            );
        }
        out.push('\n');
    }
    if let Some((content_type, body)) = op["requestBody"]["content"].as_object().and_then(|c| c.iter().next()) {
        let _ = writeln!(out, "**Body** ({content_type}): {}\n", type_of(&body["schema"], shapes));
    }
    if let Some(responses) = op["responses"].as_object() {
        out.push_str("**Answers**\n\n");
        for (status, response) in responses {
            let body = response["content"]
                .as_object()
                .and_then(|c| c.iter().next())
                .map(|(t, b)| format!(" ({t}): {}", type_of(&b["schema"], shapes)))
                .unwrap_or_default();
            let description = response["description"].as_str().filter(|d| !d.is_empty());
            let words = description.map(|d| format!(" {}", paragraphs(d))).unwrap_or_default();
            let _ = writeln!(out, "- `{status}`{words}{body}");
        }
        out.push('\n');
    }
}

/// The components a schema names.
fn schema_refs(schema: &Value) -> Vec<String> {
    match schema {
        Value::Object(map) => map
            .iter()
            .flat_map(|(k, v)| match (k.as_str(), v) {
                ("$ref", Value::String(r)) => vec![r.trim_start_matches("#/components/schemas/").to_string()],
                _ => schema_refs(v),
            })
            .collect(),
        Value::Array(items) => items.iter().flat_map(schema_refs).collect(),
        _ => Vec::new(),
    }
}

/// An OpenAPI schema in words: `text`, `list of [Alert](#alert)`, `number or null`.
fn type_of(schema: &Value, shapes: &mut BTreeSet<String>) -> String {
    if let Some(r) = schema["$ref"].as_str() {
        let name = r.trim_start_matches("#/components/schemas/").to_string();
        let link = format!("[`{name}`](#{})", anchor(&name));
        shapes.insert(name);
        return link;
    }
    for key in ["oneOf", "anyOf", "allOf"] {
        if let Some(branches) = schema[key].as_array() {
            let words: Vec<String> = branches.iter().map(|b| type_of(b, shapes)).collect();
            return words.join(" or ");
        }
    }
    if let Some(values) = schema["enum"].as_array() {
        return values
            .iter()
            .map(|v| format!("`{}`", v.as_str().map_or(v.to_string(), str::to_string)))
            .collect::<Vec<_>>()
            .join(", ");
    }
    let one = |t: &str, shapes: &mut BTreeSet<String>| match t {
        "string" => match schema["format"].as_str() {
            Some("date-time") => "time (RFC 3339)".to_string(),
            Some("binary") => "bytes".to_string(),
            _ => "text".to_string(),
        },
        "integer" | "number" => "number".into(),
        "boolean" => "true or false".into(),
        "array" => format!("list of {}", type_of(&schema["items"], shapes)),
        "object" => match &schema["additionalProperties"] {
            Value::Object(_) => format!("map of name to {}", type_of(&schema["additionalProperties"], shapes)),
            _ => "object".into(),
        },
        "null" => "null".into(),
        other => other.into(),
    };
    match &schema["type"] {
        Value::String(t) => one(t, shapes),
        Value::Array(types) => {
            let words: Vec<String> = types.iter().filter_map(Value::as_str).map(|t| one(t, shapes)).collect();
            words.join(" or ")
        }
        _ => "any JSON".into(),
    }
}

fn shape(out: &mut String, name: &str, schema: &Value) {
    let _ = writeln!(out, "### `{name}`\n");
    if let Some(d) = schema["description"].as_str() {
        let _ = writeln!(out, "{}\n", paragraphs(d));
    }
    let mut ignored = BTreeSet::new();
    match schema["properties"].as_object() {
        Some(props) => {
            let required: BTreeSet<&str> =
                schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            out.push_str("| Field | Type | |\n|---|---|---|\n");
            for (field, p) in props {
                let optional = if required.contains(field.as_str()) { "" } else { " (optional)" };
                let _ = writeln!(
                    out,
                    "| `{field}`{optional} | {} | {} |",
                    type_of(p, &mut ignored),
                    cell(p["description"].as_str().unwrap_or_default())
                );
            }
            out.push('\n');
        }
        None => {
            let _ = writeln!(out, "{}\n", type_of(schema, &mut ignored));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The configuration files

fn config() -> Result<Vec<Page>> {
    let mut list = String::new();
    for s in &ductus_core::schema::SCHEMAS {
        let schema: Value = serde_json::from_str(s.text)?;
        let first = schema["description"].as_str().unwrap_or_default();
        let first = paragraphs(first).split("\n\n").next().unwrap_or_default().to_string();
        let _ = writeln!(list, "| [`{}`]({}.md) | {} |", s.title, page_name(s.name), cell(&first));
    }
    let overview = format!(
        "# Configuration files

A project is a folder of plain files, kept in Git: what the engine runs is what's in them. \
These pages list every setting each file takes, with what it does, why and when you'd use it, \
its default and an example.

| File | What it holds |
|---|---|
{list}
**Values from the environment.** In interface.yaml, resources.yaml and the `alerts:` section of \
ductus.yaml, any value may be `${{NAME}}` (from `environments/<env>.yaml`) or `${{secret:NAME}}` \
(from the encrypted `secrets/<env>.json`), filled in for the environment the engine runs in. A \
value that is only a reference keeps the variable's type: `port: ${{EPIC_PORT}}` is a number.

**In your editor.** `ductus types` (and `ductus test`, `ductus validate`) writes these files' \
JSON Schemas into the project (`.ductus/schema/`) and tells VS Code where they are, so with the \
YAML extension (Red Hat's) you get completion, these descriptions on hover, and mistakes \
underlined as you type. The schemas come with the engine you have installed, so they match it; \
run `ductus types` again after an upgrade. They're also in the repository, `docs/schema/`.

**Durations** are written with their unit: `500ms`, `90s`, `15m`, `24h`, `7d`.
"
    );
    let mut pages = vec![Page::new("config/index.md", "Configuration files", 1, overview)];
    for s in &ductus_core::schema::SCHEMAS {
        let schema: Value = serde_json::from_str(s.text)?;
        let mut text = format!("# `{}`\n\n", s.title);
        if let Some(d) = schema["description"].as_str() {
            let _ = writeln!(text, "{}\n", paragraphs(d));
        }
        let _ = writeln!(
            text,
            "Schema for editors: `docs/schema/{}` (written into a project by `ductus types`). Files: `{}`.\n",
            s.name,
            s.files.join("`, `")
        );
        let settings = Settings::of(&schema);
        text.push_str(&settings.out);
        pages.push(Page::new(&format!("config/{}.md", page_name(s.name)), s.title, 2, text));
    }
    Ok(pages)
}

/// The settings a guide must explain, by page (`interface`) and heading (`source.mllp`): each
/// file's top-level settings and their connectors (`source.mllp`, `databases.<name>.postgres`,
/// `format.csv`). A test holds the guides to it, so no setting is only in the reference.
#[cfg(test)]
fn subjects() -> Result<Vec<(&'static str, String)>> {
    let mut out = Vec::new();
    for s in &ductus_core::schema::SCHEMAS {
        let schema: Value = serde_json::from_str(s.text)?;
        let settings = Settings::of(&schema);
        for path in settings.subjects {
            out.push((page_name(s.name), path));
        }
    }
    Ok(out)
}

fn page_name(schema: &str) -> &str {
    schema.trim_end_matches(".json")
}

/// The settings of one file, as headings by their path (`destination.mllp.host`).
struct Settings<'a> {
    root: &'a Value,
    /// Definitions already described, and where.
    seen: BTreeMap<String, String>,
    /// The top-level settings and their connectors, in the order described (`subjects`).
    subjects: Vec<String>,
    out: String,
}

/// The pattern of a `${...}` reference: a branch the generator adds beside every typed value.
const REFERENCE: &str = r"^\$\{[^}]+\}$";

/// A schema with its `$ref` followed (and `allOf: [one]` unwrapped), and the reference branch
/// left out; with the definition's name, if it is one.
pub(crate) fn resolve<'b>(root: &'b Value, node: &'b Value) -> (&'b Value, Option<String>) {
    if let Some(r) = node["$ref"].as_str() {
        let target = root.pointer(r.trim_start_matches('#')).unwrap_or(&Value::Null);
        let name = r.trim_start_matches("#/definitions/");
        let (resolved, _) = resolve(root, target);
        return (resolved, (!name.contains('/')).then(|| name.to_string()));
    }
    if let Some([one]) = node["allOf"].as_array().map(Vec::as_slice) {
        return resolve(root, one);
    }
    // An optional setting (`anyOf: [X, null]`) or one that may be a reference is X.
    if let Some(branches) = node["anyOf"].as_array() {
        let real: Vec<&Value> = branches.iter().filter(|b| b["pattern"] != REFERENCE && b["type"] != "null").collect();
        if let [one] = real.as_slice()
            && real.len() < branches.len()
        {
            return resolve(root, one);
        }
    }
    (node, None)
}

/// The branches a value may take, references and `null` left out.
pub(crate) fn branches(node: &Value) -> Vec<&Value> {
    ["anyOf", "oneOf"]
        .iter()
        .filter_map(|k| node[*k].as_array())
        .flatten()
        .filter(|b| b["pattern"] != REFERENCE && b["type"] != "null")
        .collect()
}

/// A setting's type in words: `duration`, `text`, `` `strict`, `relaxed` ``, `list of text`.
fn setting_type(root: &Value, node: &Value) -> String {
    if let Some(t) = node["x-type"].as_str() {
        return t.to_string();
    }
    let (node, _) = resolve(root, node);
    if let Some(t) = node["x-type"].as_str() {
        return t.to_string();
    }
    let quoted = |v: &Value| format!("`{}`", v.as_str().map_or(v.to_string(), str::to_string));
    if let Some(values) = node["enum"].as_array() {
        return values.iter().map(quoted).collect::<Vec<_>>().join(", ");
    }
    let options = branches(node);
    if !options.is_empty() {
        if options.iter().all(|b| b.get("const").is_some()) {
            return options.iter().map(|b| quoted(&b["const"])).collect::<Vec<_>>().join(", ");
        }
        let words: BTreeSet<String> = options.iter().map(|b| setting_type(root, b)).collect();
        return words.into_iter().collect::<Vec<_>>().join(", or ");
    }
    let one = |t: &str| match t {
        "string" => "text".to_string(),
        "integer" | "number" => "number".into(),
        "boolean" => "`true` or `false`".into(),
        "array" => format!("list of {}", setting_type(root, &node["items"])),
        "object" if node["properties"].is_object() => "settings, below".into(),
        "object" => match &node["additionalProperties"] {
            Value::Object(v) if !v.is_empty() => {
                format!("names, each with {}", setting_type(root, &node["additionalProperties"]))
            }
            _ => "names and values of your own".into(),
        },
        other => other.into(),
    };
    match &node["type"] {
        Value::String(t) => one(t),
        Value::Array(types) => {
            types.iter().filter_map(Value::as_str).filter(|t| *t != "null").map(one).collect::<Vec<_>>().join(" or ")
        }
        _ => "any value".into(),
    }
}

impl<'a> Settings<'a> {
    /// A whole file's settings, described.
    fn of(schema: &'a Value) -> Self {
        let mut settings = Settings { root: schema, seen: BTreeMap::new(), subjects: Vec::new(), out: String::new() };
        settings.children(schema, "");
        settings
    }

    /// Describe the settings under `node` (its properties, those of its branches, a map's values).
    fn children(&mut self, node: &Value, path: &str) {
        let root = self.root;
        let (node, _) = resolve(root, node);
        let node = node.clone();
        let required: BTreeSet<String> =
            node["required"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
        let mut done = BTreeSet::new();
        // (key, schema, required, a connector: the one key a branch requires, `{ mllp: … }`, with
        // or without the options every branch shares beside it, as a destination's)
        let mut properties: Vec<(String, Value, bool, bool)> = Vec::new();
        if let Some(props) = node["properties"].as_object() {
            for (k, v) in props {
                properties.push((k.clone(), v.clone(), required.contains(k), false));
            }
        }
        for branch in branches(&node) {
            let (branch, _) = resolve(root, branch);
            if let Some(props) = branch["properties"].as_object() {
                let connector = match branch["required"].as_array().map(Vec::as_slice) {
                    Some([only]) => only.as_str(),
                    _ => None,
                };
                for (k, v) in props {
                    properties.push((k.clone(), v.clone(), false, connector == Some(k.as_str())));
                }
            }
        }
        // A file's own settings, and the connectors of those (not of their settings in turn).
        let top = path.replace(".<name>", "").split('.').filter(|p| !p.is_empty()).count();
        for (key, value, required, connector) in properties {
            if done.insert(key.clone()) {
                let path = if path.is_empty() { key } else { format!("{path}.{key}") };
                if top == 0 || connector && top == 1 {
                    self.subjects.push(path.clone());
                }
                self.setting(&path, &value, required);
            }
        }
        if let Value::Object(values) = &node["additionalProperties"]
            && !values.is_empty()
        {
            let value = Value::Object(values.clone());
            let (resolved, _) = resolve(root, &value);
            if resolved["properties"].is_object() || !branches(resolved).is_empty() {
                let inner = format!("{path}.<name>");
                self.children(&value, &inner);
            }
        }
        if let Some(items) = node["items"].as_object() {
            self.children(&Value::Object(items.clone()), path);
        }
    }

    fn setting(&mut self, path: &str, node: &Value, required: bool) {
        let root = self.root;
        let _ = writeln!(self.out, "### `{path}`\n");
        let mut facts = vec![format!("**Type:** {}", setting_type(root, node))];
        if required {
            facts.push("**Required**".into());
        }
        let _ = writeln!(self.out, "{}\n", facts.join(" · "));
        let (resolved, definition) = resolve(root, node);
        let description = node["description"].as_str().or(resolved["description"].as_str()).unwrap_or_default();
        if !description.is_empty() {
            let _ = writeln!(self.out, "{}\n", paragraphs(description));
        }
        // Settings of its own: properties, a connector's (a branch with properties), a map's or a
        // list's values with properties.
        let nested = |v: &Value| {
            let (r, _) = resolve(root, v);
            r["properties"].is_object() || branches(r).iter().any(|b| resolve(root, b).0["properties"].is_object())
        };
        let has_children = nested(resolved)
            || resolved["additionalProperties"].is_object() && nested(&resolved["additionalProperties"])
            || resolved["items"].is_object() && nested(&resolved["items"]);
        if !has_children {
            return;
        }
        // A map's values or a list's items that are a definition count as that definition.
        let definition = definition.or_else(|| {
            let inner = resolved["additionalProperties"].as_object().map(|v| Value::Object(v.clone()));
            inner.and_then(|v| v["$ref"].as_str().map(|r| r.trim_start_matches("#/definitions/").to_string()))
        });
        if let Some(name) = &definition {
            if let Some(other) = self.seen.get(name) {
                let _ =
                    writeln!(self.out, "Its settings are those of [`{other}`](#{}).\n", anchor(&format!("`{other}`")));
                return;
            }
            self.seen.insert(name.clone(), path.to_string());
        }
        let node = node.clone();
        self.children(&node, path);
    }
}

// ---------------------------------------------------------------------------------------------
// Validate findings, Event Log IDs, metrics, audit actions

fn validate_codes() -> Page {
    let mut text = String::from(
        "# Validate findings

What `ductus validate` reports, by code. The text output prints each finding on a line of its own \
(`✗` an error, `⚠` a warning, `note:` what wasn't checked); `ductus validate --json` gives the \
same findings to tools, with the code, the file and the line and column of the key or code it's \
about ([testing guide](../write/testing.md#for-editors-and-ci-json)). Errors make the project \
invalid (exit 1); warnings and notes don't.

Codes are stable: a check keeps its code, a new check gets a new one, and a retired code isn't \
reused. Three families come from elsewhere:

- **`TS` followed by a number** (`TS2322`): TypeScript's own errors, with `source: typescript` in \
the JSON. VS Code's TypeScript server shows them as you type; `validate` checks with the \
TypeScript 7 `tsc` installed beside `ductus` (the same on every machine, the deploy gate's \
included), and its last line names the version: `✓ types: no errors (TypeScript 7.1.2)`. Without \
that `tsc` the project isn't called valid (`DUC126`).
- **`DX1` to `DX6`**: Ductus's checks of interface code: writing to the global scope (`DX1`), \
changing built-in prototypes (`DX2`), mutable state in a shared library (`DX3`) ([the shared \
pool](../shared-pool.md)), a database or API name computed at run time (`DX4`) \
([lookups](../write/lookups.md)), a `debugger;` statement, which pauses every debugging \
session (`DX5`) ([debugging](../write/debugging.md)), and shared code its authors marked \
`@deprecated`, where it's imported (`DX6`) ([changing shared \
code](../write/index.md#changing-or-removing-shared-code)).
- **`DUC` followed by three digits**: everything else, below. For the five files, the last digit \
says how far loading got: 0 not YAML, 1 a `${...}` value the environment doesn't have, 2 a \
setting that doesn't exist or has the wrong kind of value, 3 a rule between settings, 4 the file \
can't be read.

| Code | Usually | What it means, and what to do |
|---|---|---|
",
    );
    for c in crate::findings::CODES {
        let _ = writeln!(text, "| `{}` | {} | **{}** {} |", c.code, c.severity, cell(c.title), cell(c.about));
    }
    Page::new("validate.md", "Validate findings", 1, text)
}

fn doctor_codes() -> Page {
    let mut text = String::from(
        "# Doctor findings

Besides timing durable commits, `ductus doctor` reads the engine's Postgres settings that \
decide whether a commit is durable, how much the server caches, whether there are connections \
for an engine and a handover, whether old rows are cleaned up, and whether its log is being archived when it's set to be (one query of `pg_settings` \
and a count of `pg_stat_activity`, on its own connection). Its `settings` line shows each as \
set, after the Postgres version and the day the PostgreSQL project stops supporting that major \
version (`Postgres 18.6 (supported until 2030-11-14)`: the dates are carried in the program, \
updated with its releases); each finding below is said after it with its code.

A **warning** is a risk to messages or to a start, and makes the check a warning. A **note** is \
tuning (marked `(tuning)`) and leaves the check passed: Postgres's defaults are sized to start on \
any machine, not for a database server of its own. Doctor says what a setting is and what it's \
usually set to, never a number for the database's server, whose RAM and disks it can't see \
unless it runs there. To see what a change does, [`ductus bench`](cli/bench.md) before and \
after, and `ductus bench compare` the two.

| Code | Kind | What it means, and what to do |
|---|---|---|
",
    );
    for c in ductus_runtime::pg_settings::CODES {
        let _ = writeln!(text, "| `{}` | {} | **{}** {} |", c.code, c.severity, cell(c.title), cell(c.about));
    }
    text.push_str(
        "
## Database health

Doctor also reads Postgres's statistics of the engine's own tables and indexes (`health`), as the \
engine does every hour ([database health](../operate/database.md)): catalogs and statistics \
views only, nothing scanned. Its line gives the score (100, less 15 for each warning) and each \
finding below is said after it with the table or index and the statement that fixes it. With \
`database: { maintenance: auto }` (the default) the engine runs those statements itself, what \
holds a table only in `database.window`; the Database page and `GET /database` show the same.

| Code | Kind | What it means, and what to do |
|---|---|---|
",
    );
    for c in ductus_runtime::maintenance::CODES {
        let _ = writeln!(text, "| `{}` | {} | **{}** {} |", c.code, c.severity, cell(c.title), cell(c.about));
    }
    Page::new("doctor.md", "Doctor findings", 1, text)
}

fn event_log() -> Page {
    use crate::service::messages::{ABOUT, MESSAGES};
    let mut text = String::from(
        "# Event Log IDs

On Windows, the service writes what operations teams watch for to the Application log, source \
`Ductus`, with these IDs; Event Viewer shows the text below. Everything else goes only to the \
log files in `C:\\ProgramData\\Ductus\\logs`. Errors not listed here are event 1100, written at \
most once a minute for each kind of message, so the log can't flood. On Linux, the same lines \
are in the journal (`journalctl -u ductus`).

",
    );
    for (id, level, about) in ABOUT {
        let message = MESSAGES.iter().find(|(m, _)| m == id).map_or("", |(_, t)| t);
        let message = message.replace("%n", "\n").replace("%1", "…").replace("%2", "…");
        let first = message.lines().next().unwrap_or_default();
        let _ = writeln!(text, "## {id} · {level}\n\n{about}\n\n> {first}\n");
    }
    Page::new("event-log.md", "Event Log IDs", 1, text)
}

fn metrics() -> Page {
    let mut text = String::from(
        "# Prometheus metrics

`GET /api/v1/metrics` serves these in Prometheus's text format, for Prometheus, Grafana Agent, \
Datadog or anything else that scrapes it. It needs a token like every other call: in \
Prometheus's scrape configuration, `metrics_path: /api/v1/metrics` and `authorization: { \
credentials: dux_… }` (a viewer token: `ductus token create prometheus --role viewer`).

Counters and histograms count from when the engine started (`rate()` and `increase()` handle \
restarts); queue sizes are read from the database at each scrape. Each destination adds a series \
per family, so very many destinations mean many series.

| Metric | Type | Labels | What it measures |
|---|---|---|---|
",
    );
    for m in ductus_runtime::api::METRICS {
        let labels = if m.labels.is_empty() { String::new() } else { format!("`{}`", m.labels.replace(", ", "`, `")) };
        let _ = writeln!(text, "| `{}` | {} | {labels} | {} |", m.name, m.kind, cell(m.help));
    }
    Page::new("metrics.md", "Prometheus metrics", 1, text)
}

fn audit() -> Page {
    let mut text = String::from(
        "# Audit actions

The audit log records who did what, to what, from where, and how it ended: on the Audit page of \
the web UI (with the `audit` permission), through `GET /api/v1/audit`, and with `ductus audit \
export` on the server. Each row has one of these actions. Rows are kept `audit.keep` (six years \
unless ductus.yaml says otherwise).

| Action | What happened |
|---|---|
",
    );
    for (action, about) in ductus_store::AUDIT_ACTIONS {
        let _ = writeln!(text, "| `{action}` | {} |", cell(about));
    }
    Page::new("audit.md", "Audit actions", 1, text)
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    /// The command line's reference is its help: every command and option must say what it does.
    #[test]
    fn every_command_and_option_says_what_it_does() {
        fn walk(command: &clap::Command, path: &str, missing: &mut Vec<String>) {
            if command.get_about().is_none() {
                missing.push(path.to_string());
            }
            for arg in command.get_arguments().filter(|a| !a.is_hide_set() && !super::builtin(a)) {
                if arg.get_help().is_none() && arg.get_long_help().is_none() {
                    missing.push(format!("{path} {}", arg.get_id()));
                }
            }
            for sub in command.get_subcommands().filter(|c| !c.is_hide_set() && c.get_name() != "help") {
                walk(sub, &format!("{path} {}", sub.get_name()), missing);
            }
        }
        let mut root = crate::Cli::command();
        root.build();
        let mut missing = Vec::new();
        walk(&root, "ductus", &mut missing);
        assert!(missing.is_empty(), "{} without help:\n{}", missing.len(), missing.join("\n"));
    }

    fn docs() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs")
    }

    /// Every page of the book, as (path under docs/, text).
    fn pages() -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut todo = vec![docs()];
        while let Some(dir) = todo.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()) {
                if entry.is_dir() {
                    todo.push(entry);
                } else if entry.extension().is_some_and(|e| e == "md") {
                    let name = entry.strip_prefix(docs()).unwrap().to_string_lossy().replace('\\', "/");
                    out.push((name, std::fs::read_to_string(&entry).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    /// The pages that explain (the guides): not the reference, the nuances, the architecture,
    /// the database's description or the link's protocol, which list or specify rather than explain.
    fn guide(page: &str) -> bool {
        const NOT: [&str; 6] =
            ["SUMMARY.md", "STYLE.md", "architecture.md", "schema.md", "shared-pool.md", "link-protocol.md"];
        !page.starts_with("reference/") && !page.starts_with("nuances/") && !NOT.contains(&page)
    }

    /// The nuances' index lists every nuance, by subject and by level, as the pages have them now.
    #[test]
    fn the_nuances_index_is_current() {
        let path = docs().join("nuances/index.md");
        let text = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        let lists = super::nuance_lists(&docs()).unwrap();
        assert!(lists.matches("\n- [").count() > 200, "too few nuances listed:\n{lists}");
        assert!(
            super::with_nuance_lists(&text, &lists).unwrap() == text,
            "nuances/index.md is out of date: run `ductus reference docs` (check.sh does)"
        );
    }

    /// No orphan nuance: every entry on the nuances' pages is linked from a guide page it affects,
    /// so someone reading how to do a thing meets what could surprise them while doing it.
    #[test]
    fn every_nuance_is_linked_from_a_guide() {
        let mut linked = std::collections::BTreeSet::new();
        for (_, text) in pages().iter().filter(|(p, _)| guide(p)) {
            for target in text.split("](").skip(1).filter_map(|rest| rest.split(')').next()) {
                let Some((file, anchor)) = target.split_once('#') else { continue };
                if let Some(page) = file.rsplit_once("nuances/").and_then(|(_, p)| p.strip_suffix(".md")) {
                    linked.insert((page.to_string(), anchor.to_string()));
                }
            }
        }
        let (mut seen, mut orphans) = (0, Vec::new());
        for (page, text) in pages().iter().filter(|(p, _)| p.starts_with("nuances/") && *p != "nuances/index.md") {
            let page = page.trim_start_matches("nuances/").trim_end_matches(".md");
            for heading in text.lines().filter_map(|l| l.strip_prefix("## ")) {
                seen += 1;
                let anchor = super::anchor(heading);
                if !linked.contains(&(page.to_string(), anchor.clone())) {
                    orphans.push(format!("{heading} (link it as nuances/{page}.md#{anchor})"));
                }
            }
        }
        assert!(seen > 200, "only {seen} nuances found: has the layout of docs/nuances/ changed?");
        assert!(
            orphans.is_empty(),
            "{} nuances no guide page links to: link each from the page it affects (docs/STYLE.md):\n{}",
            orphans.len(),
            orphans.join("\n")
        );
    }

    /// The `#anchor`s of reference/config/<page>.md that a page links to, as (page, anchor).
    fn config_links(text: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for target in text.split("](").skip(1).filter_map(|rest| rest.split(')').next()) {
            let Some((file, anchor)) = target.split_once('#') else { continue };
            if let Some(page) = file.rsplit_once("reference/config/").and_then(|(_, p)| p.strip_suffix(".md")) {
                out.push((page.to_string(), anchor.to_string()));
            }
        }
        out
    }

    /// No orphan setting: every top-level setting of each configuration file, and each of their
    /// connectors, is linked from a guide that explains it, not only listed in the reference.
    #[test]
    fn every_setting_is_explained_in_a_guide() {
        let linked: std::collections::BTreeSet<(String, String)> =
            pages().iter().filter(|(p, _)| guide(p)).flat_map(|(_, t)| config_links(t)).collect();
        let subjects = super::subjects().unwrap();
        // Top-level settings and connectors alike, or the walk has stopped seeing one kind.
        for expected in
            ["retention", "source.mllp", "destinations.<name>.http", "databases.<name>.postgres", "format.csv"]
        {
            assert!(subjects.iter().any(|(_, p)| p == expected), "`{expected}` isn't among the settings to explain");
        }
        let mut orphans = Vec::new();
        for (page, path) in subjects {
            let anchor = super::anchor(&format!("`{path}`"));
            if !linked.contains(&(page.to_string(), anchor.clone())) {
                orphans.push(format!("{page}.md: `{path}` (link it as reference/config/{page}.md#{anchor})"));
            }
        }
        assert!(
            orphans.is_empty(),
            "{} settings no guide explains: explain each where it belongs and link it (docs/STYLE.md):\n{}",
            orphans.len(),
            orphans.join("\n")
        );
    }

    /// The fenced blocks of `lang` in a page, each as its lines joined with `\n`.
    fn fenced(text: &str, lang: &str) -> Vec<String> {
        let (mut blocks, mut open): (Vec<String>, Option<Vec<&str>>) = (Vec::new(), None);
        for line in text.lines() {
            match open.as_mut() {
                None if line.trim_end() == format!("```{lang}") => open = Some(Vec::new()),
                Some(lines) if line.trim_end() == "```" => {
                    blocks.push(lines.join("\n"));
                    open = None;
                }
                Some(lines) => lines.push(line),
                None => {}
            }
        }
        blocks
    }

    /// The code on the "Write interfaces" pages is the guides' example project's: every TypeScript
    /// block there starts with the path of a file in `examples/guides` (`// lib/codes.ts`, with
    /// `, in part` for a piece of it) and is in that file as written. A TypeScript block on any
    /// other guide page that names such a path is checked the same way. The project's own tests
    /// and `validate` run in the CLI tests (`the_guides_example_project_passes_its_tests_and_validate`),
    /// so every example on those pages has run.
    #[test]
    fn the_guides_code_is_the_example_projects() {
        let project = docs().join("../examples/guides");
        let (mut checked, mut wrong) = (0, Vec::new());
        for (page, text) in pages().iter().filter(|(p, _)| guide(p)) {
            for block in fenced(&text.replace("\r\n", "\n"), "ts") {
                let (first, body) = block.split_once('\n').unwrap_or((&block, ""));
                let path = first.strip_prefix("// ").map(|p| p.strip_suffix(", in part").unwrap_or(p));
                let Some(path) = path.filter(|p| p.starts_with("interfaces/") || p.starts_with("lib/")) else {
                    if page.starts_with("write/") {
                        wrong.push(format!("{page}: a block that doesn't start with its file's path: {first}"));
                    }
                    continue;
                };
                checked += 1;
                match std::fs::read_to_string(project.join(path)) {
                    Err(_) => wrong.push(format!("{page}: `{path}` isn't a file of examples/guides")),
                    Ok(file) if !file.replace("\r\n", "\n").contains(body) => {
                        wrong.push(format!("{page}: the block from `{path}` isn't in that file as written"))
                    }
                    Ok(_) => {}
                }
            }
        }
        assert!(checked >= 20, "only {checked} blocks checked: has the way they're marked changed?");
        assert!(wrong.is_empty(), "{} blocks disagree with examples/guides:\n{}", wrong.len(), wrong.join("\n"));
    }

    /// The pages show what the v0.6 demo runs: a block on the line after
    /// `<!-- scripts/demo-v06.sh -->` is from the demo's transcript, so each of its `$ ` commands
    /// is one the demo gives `run`, or `gap` (which runs it while a sender sends); an `@NAME@`
    /// there stands for a package's version. A demo step can't change without the pages that
    /// show it.
    #[test]
    fn the_pages_show_what_the_v06_demo_runs() {
        let demo = std::fs::read_to_string(docs().join("../scripts/demo-v06.sh")).unwrap().replace("\r\n", "\n");
        fn command(line: &str) -> Option<&str> {
            let l = line.trim_start();
            let quoted = l.strip_prefix("run '").or_else(|| Some(&l[l.strip_prefix("gap ")?.find('\'')? + 5..]))?;
            quoted.strip_suffix('\'')
        }
        let runs: Vec<&str> = demo.lines().filter_map(command).collect();
        assert!(
            runs.len() >= 20,
            "only {} `run '…'` lines in demo-v06.sh: has the way it runs them changed?",
            runs.len()
        );
        let (mut checked, mut wrong) = (0, Vec::new());
        for (page, text) in pages().iter().filter(|(p, _)| guide(p)) {
            let text = text.replace("\r\n", "\n");
            let mut lines = text.lines();
            while let Some(line) = lines.next() {
                if line.trim_end() != "<!-- scripts/demo-v06.sh -->" {
                    continue;
                }
                if !lines.next().is_some_and(|l| l.starts_with("```")) {
                    wrong.push(format!("{page}: the marker isn't right above a fenced block"));
                    continue;
                }
                for cmd in lines.by_ref().take_while(|l| l.trim_end() != "```").filter_map(|l| l.strip_prefix("$ ")) {
                    checked += 1;
                    if !runs.iter().any(|r| same_command(r, cmd)) {
                        wrong.push(format!("{page}: `{cmd}` isn't a command demo-v06.sh runs"));
                    }
                }
            }
        }
        assert!(checked >= 10, "only {checked} commands checked: are the pages' blocks still marked?");
        assert!(wrong.is_empty(), "{} commands differ from the demo's:\n{}", wrong.len(), wrong.join("\n"));
    }

    /// A demo command, with `@NAME@` standing for a version (letters, digits, `.~+-`), against a
    /// command as a page shows it.
    fn same_command(pattern: &str, cmd: &str) -> bool {
        fn rest(parts: &[&str], cmd: &str) -> bool {
            let Some((literal, more)) = parts.split_first() else { return cmd.is_empty() };
            let Some(cmd) = cmd.strip_prefix(literal) else { return false };
            let Some((_, more)) = more.split_first() else { return cmd.is_empty() };
            (1..=cmd.len())
                .take_while(|&n| {
                    cmd.as_bytes()[n - 1].is_ascii_alphanumeric() || b".~+-".contains(&cmd.as_bytes()[n - 1])
                })
                .any(|n| rest(more, &cmd[n..]))
        }
        rest(&pattern.split('@').collect::<Vec<_>>(), cmd)
    }

    #[test]
    fn a_demo_command_matches_with_its_versions() {
        let archive = "sudo -u ductus ./ductus-@ARCHIVE_NEW@/ductus upgrade --check";
        assert!(same_command(archive, "sudo -u ductus ./ductus-0.6.0-dev.2/ductus upgrade --check"));
        assert!(same_command("apt install ./ductus_@DEB_OLD@_amd64.deb", "apt install ./ductus_0.6.0~dev.1_amd64.deb"));
        assert!(!same_command("apt install ./ductus_@DEB_OLD@_amd64.deb", "apt install ./ductus__amd64.deb"));
        assert!(!same_command(archive, "sudo -u ductus ./ductus-0.6.0/ductus upgrade --check --json"));
        assert!(same_command("cd /tmp", "cd /tmp") && !same_command("cd /tmp", "cd /tmp/x"));
    }

    /// Text decoded twice (UTF-8 read as Windows-1252 and saved again) shows as `Â·` and `â€¦`:
    /// it reached the reference pages once from a source file.
    #[test]
    fn no_page_has_mangled_characters() {
        let mut found = Vec::new();
        for (page, text) in pages() {
            for (n, line) in text.lines().enumerate() {
                if ["Â", "â€", "\u{FFFD}"].iter().any(|bad| line.contains(bad)) {
                    found.push(format!("{page}:{}: {line}", n + 1));
                }
            }
        }
        assert!(found.is_empty(), "mangled characters:\n{}", found.join("\n"));
    }
}
