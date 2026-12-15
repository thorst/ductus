//! `ductus deploy` (0.7.4.4): send a release to an engine in release mode and deploy it there
//! (`POST /releases` when it's a file the engine hasn't stored, then `POST /deployments`), and
//! say what happened: this environment's rules, the "replaces" check, the gate (run or reused),
//! the handover's steps and what changed.
//!
//! 0.7.4.4.3: **promotion and rollback.** A file deployed gets the record of where it went written
//! into it (its id unchanged: the record isn't in the id), so the next environment, which may
//! require it (`DUCTUS_DEPLOY_REQUIRES`), can read it. `--from URL` fetches a stored release from
//! one engine with that record (`GET /releases/{id}/file`) and deploys it to another.
//! `--rollback [ID]` goes back to a release that ran there before.

use anyhow::{Context, Result, bail};
use ductus_runtime::release;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

pub struct Deploy {
    /// A release file, or a stored release's id (or its start); None: a rollback's default.
    pub release: Option<String>,
    pub to: String,
    pub token: Option<String>,
    /// Promote: the engine to fetch the release from, and its token (default: `token`).
    pub from: Option<String>,
    pub from_token: Option<String>,
    pub rollback: bool,
    pub reason: Option<String>,
    pub force: bool,
    pub all_tests: bool,
    /// Refuse what only a handover applies (`--in-place-only`).
    pub in_place_only: bool,
    /// Only these interfaces of the release (`--interface`): the engine composes a release of its own.
    pub interfaces: Vec<String>,
    /// `--as-of`: the release that ran there then.
    pub as_of: Option<chrono::DateTime<chrono::Utc>>,
    /// `--at`: schedule it for then instead.
    pub at: Option<chrono::DateTime<chrono::Utc>>,
    pub json: bool,
    pub timeout: Duration,
}

/// A time given on the command line: RFC 3339 (`2026-12-14T08:00:00Z`), or a duration back from
/// now (`2d`, `90m`).
pub fn moment(text: &str) -> Result<chrono::DateTime<chrono::Utc>> {
    if let Ok(back) = ductus_core::config::parse_duration(text) {
        return Ok(chrono::Utc::now() - chrono::Duration::from_std(back)?);
    }
    chrono::DateTime::parse_from_rfc3339(text.trim())
        .map(|t| t.with_timezone(&chrono::Utc))
        .with_context(|| format!("`{text}`: a time like 2026-12-14T08:00:00Z, or how long ago, like 2d"))
}

/// A time ahead given on the command line: RFC 3339 (`2026-12-19T02:00:00-05:00`), or how long
/// from now (`3h`).
pub fn ahead(text: &str) -> Result<chrono::DateTime<chrono::Utc>> {
    if let Ok(on) = ductus_core::config::parse_duration(text) {
        return Ok(chrono::Utc::now() + chrono::Duration::from_std(on)?);
    }
    chrono::DateTime::parse_from_rfc3339(text.trim())
        .map(|t| t.with_timezone(&chrono::Utc))
        .with_context(|| format!("`{text}`: a time like 2026-12-19T02:00:00-05:00, or how long from now, like 3h"))
}

fn api(url: &str) -> String {
    format!("{}/api/v1", url.trim_end_matches('/'))
}

/// Deploy; Ok(true) when the release runs there.
pub async fn run(d: Deploy) -> Result<bool> {
    let token = d.token.filter(|t| !t.trim().is_empty()).context(
        "set DUCTUS_API_TOKEN to a token with the `deploy` permission (on the server: `ductus token create ci --role operator --permission deploy`)",
    )?;
    let client = reqwest::Client::builder().timeout(d.timeout).build()?;
    let base = api(&d.to);
    let reach = |base: &str| format!("can't reach the engine's API at {base} (is it running? `--to`, DUCTUS_API_URL)");
    let file = d.release.as_deref().map(Path::new).filter(|p| p.is_file());
    let say = |line: String| {
        if !d.json {
            println!("{line}");
        }
    };
    let id = match (&d.release, file, &d.from) {
        (Some(_), Some(_), Some(_)) => {
            bail!("`--from` fetches a release by its id from another engine: give the id, not a file")
        }
        (Some(given), Some(path), None) => {
            let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
            store(&client, &base, &token, bytes, &given.to_string(), &say).await?
        }
        (Some(given), None, Some(from)) => {
            let from_token = d.from_token.as_deref().filter(|t| !t.trim().is_empty()).unwrap_or(&token);
            let source = api(from);
            let response = client
                .get(format!("{source}/releases/{given}/file"))
                .bearer_auth(from_token)
                .send()
                .await
                .with_context(|| format!("can't reach the engine's API at {source} (`--from`)"))?;
            let status = response.status();
            if !status.is_success() {
                let body: Value = response.json().await.unwrap_or(Value::Null);
                bail!("fetching release {given} from {from}: {status}: {}", error(&body));
            }
            let bytes = response.bytes().await.context("reading the release fetched")?.to_vec();
            let bundle = release::read_bytes(&bytes, "the release fetched")?;
            let went: Vec<&str> = bundle.manifest.deployed.iter().map(|p| p.environment.as_str()).collect();
            say(format!(
                "fetched release {} from {from} ({}, deployed to: {})",
                release::short(&bundle.manifest.id),
                crate::admin::size(bytes.len() as i64),
                if went.is_empty() { "nowhere yet".to_string() } else { went.join(", ") }
            ));
            store(&client, &base, &token, bytes, given, &say).await?
        }
        (Some(given), None, None) if given.contains(['/', '\\']) || given.ends_with(".tar.gz") => {
            bail!("{given}: no such file (give a release file `ductus release` wrote, or a stored release's id)")
        }
        (Some(given), None, None) => given.clone(),
        (None, _, _) => String::new(), // a rollback to the default
    };
    let mut request = json!({
        "reason": d.reason, "force": d.force, "all_tests": d.all_tests, "rollback": d.rollback,
        "in_place_only": d.in_place_only, "interfaces": d.interfaces,
    });
    if !id.is_empty() {
        request["release"] = id.clone().into();
    }
    if let Some(when) = d.as_of {
        request["as_of"] = when.to_rfc3339().into();
    }
    if let Some(at) = d.at {
        request["at"] = at.to_rfc3339().into();
        say(format!("scheduling it for {}: the gate runs now…", local(at)));
        let response = client
            .post(format!("{base}/deployments"))
            .bearer_auth(&token)
            .json(&request)
            .send()
            .await
            .with_context(|| reach(&base))?;
        let status = response.status();
        let report: Value = response.json().await.unwrap_or(Value::Null);
        if status != reqwest::StatusCode::CREATED {
            bail!("{status}: {}", error(&report));
        }
        if d.json {
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            let s = &report["scheduled"];
            println!(
                "scheduled: deployment {} of release {} at {}{}",
                s["id"],
                s["short"].as_str().unwrap_or("?"),
                s["at"].as_str().and_then(|t| t.parse().ok()).map(local).unwrap_or_default(),
                match report["gate"]["id"].as_i64() {
                    Some(check) => format!(" (gate passed: check {check})"),
                    None => " (the gate runs then)".to_string(),
                }
            );
            println!("  list: ductus deploy --scheduled   cancel: ductus deploy --cancel {}", s["id"]);
        }
        return Ok(true);
    }
    say(if d.rollback {
        "rolling back: the gate runs, then it's applied (in place when it can be, else by the handover)…".to_string()
    } else if !d.interfaces.is_empty() {
        format!(
            "deploying {} only: the engine composes a release of what runs there with {} from this one, the gate runs \
             on it, then it's applied (in place when it can be, else by the handover)…",
            d.interfaces.join(", "),
            if d.interfaces.len() == 1 { "it" } else { "them" }
        )
    } else {
        "deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can \
         be, else by the handover)…"
            .to_string()
    });
    let response = client
        .post(format!("{base}/deployments"))
        .bearer_auth(&token)
        .json(&request)
        .send()
        .await
        .with_context(|| reach(&base))?;
    let status = response.status();
    let report: Value = response.json().await.unwrap_or(Value::Null);
    if report.get("outcome").is_none() {
        bail!("{status}: {}", error(&report));
    }
    if d.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", text(&report));
    }
    let ok = report["ok"] == true;
    // The record of where it went, into the file deployed: what the next environment reads.
    if ok {
        match (file, report.get("place").filter(|p| !p.is_null())) {
            (Some(path), Some(place)) => {
                let place: release::Place = serde_json::from_value(place.clone()).context("reading the record")?;
                let environment = place.environment.clone();
                if record(path, place)? {
                    say(format!("recorded in {}: deployed to {environment}", path.display()));
                }
            }
            (Some(path), None) => say(format!(
                "⚠ the engine's record isn't in yet, so {} doesn't say where it went: promote it with `--from` instead",
                path.display()
            )),
            _ => {}
        }
    }
    Ok(ok)
}

/// A time as the person at this machine reads it.
fn local(at: chrono::DateTime<chrono::Utc>) -> String {
    at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S %:z").to_string()
}

/// `ductus deploy --scheduled`: what waits, and what came of the last ones.
pub async fn scheduled(to: &str, token: Option<String>, json: bool) -> Result<bool> {
    let token = token.filter(|t| !t.trim().is_empty()).context("set DUCTUS_API_TOKEN to a token of the engine")?;
    let base = api(to);
    let response = reqwest::Client::new()
        .get(format!("{base}/deployments/scheduled"))
        .bearer_auth(&token)
        .send()
        .await
        .with_context(|| format!("can't reach the engine's API at {base} (is it running? `--to`, DUCTUS_API_URL)"))?;
    let status = response.status();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        bail!("{status}: {}", error(&body));
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
        return Ok(true);
    }
    print!("{}", scheduled_text(&body));
    Ok(true)
}

/// The scheduled deployments as a table, a line each.
fn scheduled_text(body: &Value) -> String {
    let rows = body["scheduled"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return "nothing scheduled (`ductus deploy RELEASE --at TIME -m WHY` schedules a deploy)\n".to_string();
    }
    let mut out = String::new();
    for s in &rows {
        let at = s["at"].as_str().and_then(|t| t.parse().ok()).map(local).unwrap_or_default();
        let what = match (s["rollback"] == true, s["interfaces"].as_array().filter(|i| !i.is_empty())) {
            (true, _) => format!("rollback to {}", s["short"].as_str().unwrap_or("?")),
            (false, Some(only)) => format!(
                "{} ({} only)",
                s["short"].as_str().unwrap_or("?"),
                only.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
            ),
            (false, None) => s["short"].as_str().unwrap_or("?").to_string(),
        };
        out.push_str(&format!(
            "{:>4}  {:<9}  {at}  {what}  by {}{}\n",
            s["id"].as_i64().unwrap_or_default(),
            s["state"].as_str().unwrap_or("?"),
            s["by"].as_str().unwrap_or("?"),
            s["reason"].as_str().map(|r| format!(": {r}")).unwrap_or_default()
        ));
        if let Some(outcome) = s["outcome"].as_str() {
            out.push_str(&format!("        {outcome}\n"));
        }
    }
    out
}

/// `ductus deploy --cancel ID`.
pub async fn cancel(to: &str, token: Option<String>, id: i32, json: bool) -> Result<bool> {
    let token = token.filter(|t| !t.trim().is_empty()).context(
        "set DUCTUS_API_TOKEN to a token with the `deploy` permission (on the server: `ductus token create ci --role operator --permission deploy`)",
    )?;
    let base = api(to);
    let response = reqwest::Client::new()
        .delete(format!("{base}/deployments/scheduled/{id}"))
        .bearer_auth(&token)
        .send()
        .await
        .with_context(|| format!("can't reach the engine's API at {base} (is it running? `--to`, DUCTUS_API_URL)"))?;
    let status = response.status();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        bail!("{status}: {}", error(&body));
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&body)?);
    } else {
        println!("cancelled: scheduled deployment {id} (release {}) won't run", body["short"].as_str().unwrap_or("?"));
    }
    Ok(true)
}

/// Store a release file on the engine (`POST /releases`); its id.
async fn store(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    bytes: Vec<u8>,
    name: &str,
    say: &impl Fn(String),
) -> Result<String> {
    let response = client
        .post(format!("{base}/releases"))
        .bearer_auth(token)
        .header(reqwest::header::CONTENT_TYPE, "application/gzip")
        .body(bytes)
        .send()
        .await
        .with_context(|| format!("can't reach the engine's API at {base} (is it running? `--to`, DUCTUS_API_URL)"))?;
    let status = response.status();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        bail!("storing {name} on the engine: {status}: {}", error(&body));
    }
    let short = body["short"].as_str().unwrap_or("?");
    let places = match body["new_places"].as_u64().unwrap_or(0) {
        0 => String::new(),
        1 => " (1 record of where it went added)".to_string(),
        n => format!(" ({n} records of where it went added)"),
    };
    if body["new"] == true {
        say(format!("stored release {short} on the engine{places}"));
    } else {
        say(format!("release {short} was stored on the engine before{places}"));
    }
    Ok(body["id"].as_str().context("the engine didn't say the release's id")?.to_string())
}

/// Add `place` to the release file at `path` (rewritten, the same id); false when it was there.
fn record(path: &Path, place: release::Place) -> Result<bool> {
    let mut bundle = release::read(path)?;
    if !bundle.manifest.add_place(place) {
        return Ok(false);
    }
    release::rewrite(path, &bundle.manifest, &bundle.ancestry, &bundle.files)?;
    Ok(true)
}

fn error(body: &Value) -> &str {
    body["error"].as_str().unwrap_or("no details")
}

/// The report in words.
fn text(r: &Value) -> String {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let what = if r["rollback"] == true { "rollback to release" } else { "release" };
    let names: Vec<&str> = r["branches"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let branch = match names.len() {
        0 => String::new(),
        1 => format!(", branch {}", names[0]),
        _ => format!(", branches {}", names.join(", ")),
    };
    let mut out = format!(
        "{what} {} (project {}{branch}) to environment `{}`\n",
        s(&r["short"]),
        s(&r["project"]),
        s(&r["environment"])
    );
    // Some interfaces only (`--interface`): what was taken, from which release, over what.
    let composed = &r["composed"];
    if let Some(taken) = composed["interfaces"].as_object() {
        let names: Vec<String> = taken.iter().map(|(n, what)| format!("{n} ({})", s(what))).collect();
        let made = match (composed["is_from"] == true, composed["stored"] == true) {
            (true, _) => {
                format!("it differs from what runs only there, so it's release {} itself", s(&composed["from_short"]))
            }
            (false, true) => "composed and stored now".to_string(),
            (false, false) => "composed before, the same files".to_string(),
        };
        out += &format!(
            "· {} from release {}, over {} as it runs here ({made})\n",
            names.join(", "),
            s(&composed["from_short"]),
            s(&composed["over_short"])
        );
        let differ: Vec<&str> =
            composed["project_differs"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !differ.is_empty() {
            out += &format!(
                "· the project's own files stay as they run ({} differ in {}: deploy it whole to bring them)\n",
                differ.join(", "),
                s(&composed["from_short"])
            );
        }
    }
    if r["waited_ms"].as_u64().unwrap_or(0) >= 100 {
        let secs = r["waited_ms"].as_u64().unwrap_or(0) as f64 / 1000.0;
        out += &format!("· waited {secs:.1} s for its turn (deploys and checks sent before it run one at a time)\n");
    }
    for rule in r["rules"].as_array().into_iter().flatten() {
        let mark = if r["rollback"] == true { "·" } else { "✗" };
        out += &format!("{mark} {}\n", s(rule));
    }
    if let Some(replaces) = r["replaces"].as_object().filter(|m| !m.is_empty()) {
        let mark = match (r["rollback"] == true, r["forced"] == true) {
            (true, _) => "⚠ undoes",
            (false, true) => "⚠ deployed over",
            (false, false) => "✗ would undo",
        };
        for (part, why) in replaces {
            out += &format!("{mark} {part}: {}\n", s(why));
        }
    }
    let gate = &r["gate"];
    if !gate.is_null() {
        let check = &gate["check"];
        let result = if check["ok"] == true { "passed" } else { "found problems" };
        if gate["reused"] == true {
            out += &format!(
                "gate: reused check #{} ({} by {}: {result}; nothing deployed here since)\n",
                check["id"],
                s(&check["at"]),
                s(&check["by"])
            );
        } else {
            out += &format!("gate: {result} in {} s ({})\n", check["seconds"], s(&gate["why_not_reused"]));
            // What it found (the engine keeps the whole report with the check: `GET /releases/{id}`).
            for c in check["report"]["checks"].as_array().into_iter().flatten() {
                let mark = match c["level"].as_str() {
                    Some("problem") => "✗",
                    Some("warning") => "⚠",
                    _ => continue,
                };
                out += &format!("  {mark} {}\n", s(&c["text"]));
                for line in c["more"].as_array().into_iter().flatten().take(10) {
                    out += &format!("      {}\n", s(line));
                }
            }
        }
    }
    // What it changes here, by kind: each interface, and what it needed.
    for c in r["plan"]["changes"].as_array().into_iter().flatten() {
        let what: Vec<&str> = c["what"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        // Between two messages, or restarted alone (what a start sets up changes: 0.7.5.2.4).
        let how = match c["restarts"].as_str() {
            None => "in place".to_string(),
            Some(why) => format!("in place, restarting alone: {why}"),
        };
        out += &format!("· {}: {} ({how})\n", s(&c["interface"]), what.join(", "));
    }
    // The project's own files that go in place: the environment file's variables and `console:`.
    for line in r["plan"]["project"].as_array().into_iter().flatten() {
        out += &format!("· {}\n", s(line));
    }
    for step in r["steps"].as_array().into_iter().flatten() {
        out += &format!("  {}\n", s(step));
    }
    let mark = if r["ok"] == true { "✓" } else { "✗" };
    out += &format!("{mark} {}\n", s(&r["outcome"]));
    let changes = r["changes"].as_array().cloned().unwrap_or_default();
    // An interface the deploy removed has no new version, so the record's changes leave it out.
    let removed: Vec<&str> = r["plan"]["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["what"] == serde_json::json!(["removed"]))
        .filter_map(|c| c["interface"].as_str())
        .collect();
    // An interface only a variable's new value reached (0.7.5.2.3) keeps its version: listed with
    // the values.
    let reached: Vec<(&str, String)> = r["plan"]["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| !changes.iter().any(|v| v["interface"] == c["interface"]))
        .filter_map(|c| {
            let values: Vec<String> = c["variables"]
                .as_array()?
                .iter()
                .map(|v| {
                    let side = |x: &Value| x.as_str().map_or("(not set)".to_string(), |x| format!("{x:?}"));
                    format!("{} {} → {}", s(&v["name"]), side(&v["before"]), side(&v["after"]))
                })
                .collect();
            Some((c["interface"].as_str()?, values.join(", ")))
        })
        .collect();
    if r["ok"] == true {
        match changes.len() + removed.len() + reached.len() {
            0 if r["deployment"].is_null() && r["applied"] == "in_place" => {
                out += "⚠ applied, but not recorded (the step above says why): `ductus history` won't show it\n"
            }
            0 if r["deployment"].is_null() => {
                out += "the new engine's record isn't in yet: `ductus history` shows it\n"
            }
            0 => out += "no interface's code changed (the project's own files may have)\n",
            n => {
                out += &format!("changed {n} interface{}:\n", if n == 1 { "" } else { "s" });
                for c in &changes {
                    let from = c["from"].as_str().map_or("new here".to_string(), |f| format!("{f} →"));
                    out += &format!("  {} {from} {}\n", s(&c["interface"]), s(&c["to"]));
                }
                for name in &removed {
                    out += &format!("  {name} removed\n");
                }
                for (name, values) in &reached {
                    out += &format!("  {name} new values: {values}\n");
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_ahead_is_a_moment_or_how_long_from_now() {
        let now = chrono::Utc::now();
        let in_3h = ahead("3h").unwrap();
        assert!((in_3h - now - chrono::Duration::hours(3)).num_seconds().abs() < 5);
        let back = moment("3h").unwrap();
        assert!((now - back - chrono::Duration::hours(3)).num_seconds().abs() < 5);
        assert_eq!(ahead("2026-12-19T02:00:00-05:00").unwrap().to_rfc3339(), "2026-12-19T07:00:00+00:00");
        assert!(ahead("tomorrow").unwrap_err().to_string().contains("how long from now, like 3h"));
    }

    #[test]
    fn the_scheduled_list_says_what_waits_and_what_came_of_the_rest() {
        assert!(scheduled_text(&json!({ "scheduled": [] })).starts_with("nothing scheduled"));
        let text = scheduled_text(&json!({ "scheduled": [
            { "id": 6, "state": "waiting", "at": "2026-12-19T07:00:00Z", "short": "7427b4d0a2b8", "rollback": true,
              "interfaces": [], "by": "ci", "reason": "back", "outcome": null },
            { "id": 5, "state": "done", "at": "2026-12-18T07:00:00Z", "short": "212583ebcc72", "rollback": false,
              "interfaces": ["lab"], "by": "ann", "reason": null, "outcome": "applied in place" },
        ]}));
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines[0].starts_with("   6  waiting") && lines[0].ends_with("rollback to 7427b4d0a2b8  by ci: back"),
            "{text}"
        );
        assert!(lines[1].ends_with("212583ebcc72 (lab only)  by ann"), "{text}");
        assert_eq!(lines[2], "        applied in place");
    }

    #[test]
    fn a_refusal_names_whose_work_and_the_gate_isnt_run() {
        let r = json!({
            "ok": false, "outcome": "refused: it would undo someone else's work (adt)", "short": "0a1b2c3d4e5f",
            "project": "integrations", "environment": "prod", "replaces": { "adt": "replaces 1234 (deployed … by ann)" },
            "forced": false, "gate": null, "steps": [], "deployment": null, "changes": []
        });
        let t = text(&r);
        assert!(t.contains("✗ would undo adt: replaces 1234 (deployed … by ann)"), "{t}");
        assert!(t.contains("✗ refused: it would undo") && !t.contains("gate:"), "{t}");
    }

    #[test]
    fn a_deploy_says_the_check_it_reused_and_what_changed() {
        let r = json!({
            "ok": true, "outcome": "handed over to ductus 0.7.0 (pid 9): receiving never stopped, sending paused 180 ms",
            "short": "0a1b2c3d4e5f", "project": "integrations", "environment": "prod", "replaces": {}, "forced": false,
            "gate": { "reused": true, "check": { "id": 12, "at": "2026-11-11T14:02:00Z", "by": "ci", "ok": true } },
            "steps": ["started /usr/bin/ductus (pid 9)"], "deployment": 40,
            "changes": [{ "interface": "adt", "from": "aaaaaaaaaaaa", "to": "bbbbbbbbbbbb" }, { "interface": "lab", "from": null, "to": "cccccccccccc" }]
        });
        let t = text(&r);
        assert!(t.contains("gate: reused check #12 (2026-11-11T14:02:00Z by ci: passed"), "{t}");
        assert!(
            t.contains("✓ handed over")
                && t.contains("  adt aaaaaaaaaaaa → bbbbbbbbbbbb")
                && t.contains("  lab new here cccccccccccc"),
            "{t}"
        );
    }

    /// A deploy in place says what it changed by kind, each interface applied (between two
    /// messages or restarted alone), and what needs the handover when something does.
    #[test]
    fn a_deploy_says_what_went_in_place_and_what_needs_the_handover() {
        let r = json!({
            "ok": true, "outcome": "applied in place: 1 interface took its new code between two messages; the others never paused",
            "short": "0a1b2c3d4e5f", "project": "integrations", "environment": "prod", "replaces": {}, "forced": false,
            "gate": null, "applied": "in_place",
            "plan": { "changes": [{ "interface": "adt", "what": ["code", "destination pacs added"] }], "handover_because": [] },
            "steps": ["adt: code, destination pacs added → bbbbbbbbbbbb, applied in place (3 ms)"], "deployment": 42,
            "changes": [{ "interface": "adt", "from": "aaaaaaaaaaaa", "to": "bbbbbbbbbbbb" }]
        });
        let t = text(&r);
        assert!(t.contains("· adt: code, destination pacs added (in place)"), "{t}");
        assert!(t.contains("  adt: code, destination pacs added → bbbbbbbbbbbb, applied in place (3 ms)"), "{t}");
        assert!(t.contains("✓ applied in place") && t.contains("  adt aaaaaaaaaaaa → bbbbbbbbbbbb"), "{t}");
        // An interface removed (0.7.5.2.1) has no new version: listed as removed.
        let gone = json!({
            "ok": true, "outcome": "applied in place: 1 interface was removed and stopped; the others never paused",
            "short": "0a1b2c3d4e5f", "project": "integrations", "environment": "prod", "replaces": {}, "forced": false,
            "gate": null, "applied": "in_place",
            "plan": { "changes": [{ "interface": "lab", "what": ["removed"] }], "handover_because": [] },
            "steps": ["lab: removed in place (2 ms)"], "deployment": 43, "changes": []
        });
        let t = text(&gone);
        assert!(t.contains("· lab: removed (in place)") && t.contains("changed 1 interface:\n  lab removed\n"), "{t}");
        assert!(!t.contains("no interface's code changed"), "{t}");
        // What a start sets up (0.7.5.2.4): restarted alone, said why.
        let restart = json!({
            "ok": true, "outcome": "applied in place: 1 interface was restarted alone on new settings; the others never paused",
            "short": "0a1b2c3d4e5f", "project": "integrations", "environment": "prod", "replaces": {}, "forced": false,
            "gate": null, "applied": "in_place",
            "plan": { "changes": [{ "interface": "adt", "what": ["workers"], "restarts": "`workers` changed (…)" }], "handover_because": [] },
            "steps": ["adt: workers → bbbbbbbbbbbb, restarted alone (40 ms)"], "deployment": 45,
            "changes": [{ "interface": "adt", "from": "aaaaaaaaaaaa", "to": "bbbbbbbbbbbb" }]
        });
        let r = text(&restart);
        assert!(r.contains("· adt: workers (in place, restarting alone: `workers` changed (…))"), "{r}");
        assert!(r.contains("  adt: workers → bbbbbbbbbbbb, restarted alone (40 ms)"), "{r}");
        // The project's own files read at a start: the handover, refused here.
        let project = json!({
            "ok": false, "outcome": "refused: only the handover applies it (resources.yaml changed (…)), and `in_place_only` was asked",
            "short": "0a1b2c3d4e5f", "project": "integrations", "environment": "prod", "replaces": {}, "forced": false,
            "gate": null, "plan": { "changes": [], "handover_because": ["resources.yaml changed (…)"] },
            "steps": [], "deployment": null, "changes": []
        });
        let t = text(&project);
        // A variable's new value (0.7.5.2.3): the environment file's line, and the interface it
        // reached listed with the values, its version the same.
        let moved = json!({
            "ok": true, "outcome": "applied in place: 1 interface's source changed; the others never paused",
            "short": "0a1b2c3d4e5f", "project": "integrations", "environment": "prod", "replaces": {}, "forced": false,
            "gate": null, "applied": "in_place",
            "plan": { "changes": [{ "interface": "feed", "what": ["source (MLLP_PORT)"],
              "variables": [{ "name": "MLLP_PORT", "before": "6661", "after": "6666" }] }], "handover_because": [],
              "project": ["environments/prod.yaml: MLLP_PORT \"6661\" → \"6666\""] },
            "steps": [], "deployment": 44, "changes": []
        });
        let v = text(&moved);
        assert!(v.contains("· feed: source (MLLP_PORT) (in place)\n· environments/prod.yaml: MLLP_PORT"), "{v}");
        assert!(v.contains("changed 1 interface:\n  feed new values: MLLP_PORT \"6661\" → \"6666\"\n"), "{v}");
        assert!(t.contains("✗ refused: only the handover applies it"), "{t}");
    }

    /// Some interfaces only (0.7.5.3.2): what was taken from which release, the project's files
    /// kept, and how long it waited for its turn.
    #[test]
    fn a_composed_deploy_says_what_it_took_and_what_it_kept() {
        let r = json!({
            "ok": true, "outcome": "applied in place: 1 interface took its new code between two messages; the others never paused",
            "short": "c0c0c0c0c0c0", "project": "integrations", "environment": "test", "replaces": {}, "forced": false,
            "waited_ms": 2300, "applied": "in_place",
            "composed": { "from": "0a1b", "from_short": "0a1b2c3d4e5f", "over_short": "9f8e7d6c5b4a",
                          "interfaces": { "lab": "changed" }, "project_differs": ["environments/test.yaml"],
                          "is_from": false, "stored": true },
            "gate": null, "steps": [], "deployment": 50,
            "changes": [{ "interface": "lab", "from": "aaaaaaaaaaaa", "to": "bbbbbbbbbbbb" }]
        });
        let t = text(&r);
        assert!(t.starts_with("release c0c0c0c0c0c0 (project integrations) to environment `test`\n"), "{t}");
        assert!(
            t.contains(
                "· lab (changed) from release 0a1b2c3d4e5f, over 9f8e7d6c5b4a as it runs here (composed and stored now)"
            ),
            "{t}"
        );
        assert!(
            t.contains("· the project's own files stay as they run (environments/test.yaml differ in 0a1b2c3d4e5f"),
            "{t}"
        );
        assert!(t.contains("· waited 2.3 s for its turn"), "{t}");
        let itself = json!({
            "ok": true, "outcome": "…", "short": "0a1b2c3d4e5f", "project": "integrations", "environment": "test",
            "composed": { "from_short": "0a1b2c3d4e5f", "over_short": "9f8e7d6c5b4a", "interfaces": { "lab": "added" },
                          "project_differs": [], "is_from": true, "stored": false },
            "waited_ms": 0, "steps": [], "changes": []
        });
        let t = text(&itself);
        assert!(
            t.contains("lab (added) from release 0a1b2c3d4e5f") && t.contains("so it's release 0a1b2c3d4e5f itself"),
            "{t}"
        );
        assert!(!t.contains("waited") && !t.contains("project's own files stay"), "{t}");
    }

    /// The environment's rules refuse with what to do; a rollback names what it undoes and that
    /// the rules don't hold it.
    #[test]
    fn rules_and_a_rollback_are_said() {
        let refused = json!({
            "ok": false, "outcome": "refused by this environment's rules (`rules` says why)", "short": "0a1b2c3d4e5f",
            "project": "integrations", "environment": "prod", "branches": ["feature/x"], "rollback": false,
            "rules": ["this environment takes only releases made on main (DUCTUS_DEPLOY_BRANCHES), and this one was made on `feature/x`: merge it, then release from there"],
            "replaces": {}, "forced": false, "gate": null, "steps": [], "deployment": null, "changes": []
        });
        let t = text(&refused);
        assert!(
            t.starts_with("release 0a1b2c3d4e5f (project integrations, branch feature/x) to environment `prod`"),
            "{t}"
        );
        assert!(t.contains("✗ this environment takes only releases made on main"), "{t}");
        let back = json!({
            "ok": true, "outcome": "handed over", "short": "0a1b2c3d4e5f", "project": "integrations",
            "environment": "prod", "rollback": true, "rules": ["a rollback isn't held to this environment's rules (…)"],
            "replaces": { "adt": "replaces 1234 (deployed … by bob)" }, "forced": false,
            "gate": null, "steps": [], "deployment": 41, "changes": []
        });
        let t = text(&back);
        assert!(t.starts_with("rollback to release 0a1b2c3d4e5f"), "{t}");
        assert!(t.contains("· a rollback isn't held") && t.contains("⚠ undoes adt: replaces 1234"), "{t}");
    }
}
