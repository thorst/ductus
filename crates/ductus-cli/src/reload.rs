//! `ductus reload` (0.7.5.3.1): ask the running engine to apply its project folder as it is now,
//! in place where it can (only the interfaces that changed take the change; the others never
//! pause), by the handover only for what needs it. Over the control socket where there is one
//! (Linux: the package's `/run/ductus/control`; containers; the Windows service's pipe, from an
//! elevated shell), else the engine's API (a plain `ductus run`, another machine), with a token
//! that has the `deploy` permission.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct Reload {
    /// The control socket named (`--control`, DUCTUS_CONTROL); None: the default one if it's there.
    pub control: Option<PathBuf>,
    /// The engine's API, when there's no control socket.
    pub api: String,
    pub token: Option<String>,
    pub reason: Option<String>,
    pub in_place_only: bool,
    /// Pass this command's environment along (`--with-environment`: the unit's reload, ductus.env
    /// read again): a `DUCTUS_*` value that differs hands over.
    pub with_environment: bool,
    pub json: bool,
    pub timeout: Duration,
}

/// The control socket to use: the one named, else the default when it's there (and, on Windows,
/// this account may use it).
async fn socket(named: Option<PathBuf>) -> Option<PathBuf> {
    use ductus_runtime::handover;
    if named.is_some() {
        return named;
    }
    let default = handover::default_control();
    handover::reachable(&default).await.then_some(default)
}

/// Reload; Ok(true) when the engine runs the folder as it is now.
pub async fn run(r: Reload) -> Result<bool> {
    let report = match socket(r.control.clone()).await {
        Some(path) => over_socket(&r, &path).await?,
        None => over_api(&r).await?,
    };
    let ok = report["ok"].as_bool().unwrap_or(false);
    if r.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print(&report);
    }
    Ok(ok)
}

async fn over_socket(r: &Reload, path: &std::path::Path) -> Result<Value> {
    use ductus_runtime::handover;
    let environment = r.with_environment.then(|| {
        std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect()
    });
    let request = handover::Request {
        timeout_secs: r.timeout.as_secs(),
        environment,
        asked: handover::Asked::here(r.reason.clone()),
        in_place: true,
        in_place_only: r.in_place_only,
    };
    let started = std::time::Instant::now();
    let mut said = Vec::new();
    let json = r.json;
    let done = handover::ask(path, &request, |line| {
        if !json {
            println!("{line}");
        }
        said.push(line.to_string());
    })
    .await?;
    Ok(match done.report {
        Some(report) => report,
        // An engine before 0.7.5.3 (it hands over), or a reload the handover took.
        None => json!({
            "ok": done.ok, "applied": if done.ok { "handover" } else { "refused" }, "outcome": done.text,
            "steps": said, "changes": [], "warnings": {}, "took_ms": started.elapsed().as_millis() as u64,
        }),
    })
}

async fn over_api(r: &Reload) -> Result<Value> {
    if r.with_environment {
        bail!(
            "`--with-environment` passes this command's environment over the control socket, and there's none here: \
               restart the engine to apply its environment"
        );
    }
    let given = r.token.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    // No token given, in a project whose `ductus dev` runs: that engine, with its editor token.
    let dev = match given {
        Some(_) => None,
        None => dev_engine(Path::new(".")),
    };
    let (api, token) = match (given, dev) {
        (Some(token), _) => (r.api.clone(), token),
        (None, Some((api, token))) => {
            if !r.json {
                println!("the `ductus dev` of this folder, at {api} (.ductus/dev-engine.json)");
            }
            (api, token)
        }
        (None, None) => bail!(
            "no control socket here{}, so `ductus reload` asks the engine's API: set DUCTUS_API_TOKEN to a token with \
             the `deploy` permission (`ductus token create reload --role operator --permission deploy`), and \
             DUCTUS_API_URL (`--api`) when it isn't http://127.0.0.1:7700. For a `ductus dev`, run it in the \
             project's folder",
            if cfg!(windows) { " (the Ductus service's needs an elevated shell)" } else { "" }
        ),
    };
    let base = format!("{}/api/v1", api.trim_end_matches('/'));
    let client = reqwest::Client::builder().timeout(r.timeout + Duration::from_secs(30)).build()?;
    let response = client
        .post(format!("{base}/engine/reload"))
        .bearer_auth(&token)
        .json(&json!({ "reason": r.reason, "in_place_only": r.in_place_only }))
        .send()
        .await
        .with_context(|| format!("can't reach the engine's API at {base} (is it running? `--api`, DUCTUS_API_URL)"))?;
    let status = response.status();
    let report: Value = response.json().await.unwrap_or(Value::Null);
    if report.get("outcome").is_none() {
        bail!("{status}: {}", report["error"].as_str().unwrap_or("no details"));
    }
    Ok(report)
}

/// The `ductus dev` running for the project at `root` (`.ductus/dev-engine.json`) and its editor
/// token (`.ductus/dev-token`), when both are there.
fn dev_engine(root: &Path) -> Option<(String, String)> {
    let found = crate::dev::Found::read(root)?;
    let token = std::fs::read_to_string(root.join(".ductus").join("dev-token")).ok()?;
    Some((found.api, token.trim().to_string())).filter(|(_, t)| !t.is_empty())
}

/// The report as people read it.
fn print(report: &Value) {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let applied = text(&report["applied"]);
    if applied == "handover" {
        // As `ductus handover` ends ("handed over to ductus 0.7.0 (pid 4598): …"): why it took
        // the handover was said before, as the engine went.
        match report["ok"].as_bool() {
            Some(true) => println!("{}", text(&report["outcome"])),
            _ => eprintln!("error: {}", text(&report["outcome"])),
        }
        return;
    }
    let plan = &report["plan"];
    for change in plan["changes"].as_array().into_iter().flatten() {
        let what: Vec<String> = change["what"].as_array().into_iter().flatten().map(text).collect();
        let restarts = change["restarts"].as_str().map(|r| format!(" (restarts alone: {r})")).unwrap_or_default();
        println!("  {}: {}{restarts}", text(&change["interface"]), what.join(", "));
    }
    for line in plan["project"].as_array().into_iter().flatten() {
        println!("  {}", text(line));
    }
    for step in report["steps"].as_array().into_iter().flatten() {
        println!("  {}", text(step));
    }
    for (interface, warning) in report["warnings"].as_object().into_iter().flatten() {
        println!("  ⚠ {interface}: over someone else's change: {}", text(warning));
    }
    match report["ok"].as_bool() {
        Some(true) => println!("{} ({} ms)", text(&report["outcome"]), report["took_ms"].as_u64().unwrap_or_default()),
        _ => eprintln!("error: {}", text(&report["outcome"])),
    }
}
