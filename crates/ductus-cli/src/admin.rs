//! `ductus token` (API tokens, straight in the engine's database: that's how the first one is
//! made), and through a running engine's REST API: `ductus drain` / `ductus resume`, `ductus
//! pause`, `ductus retention`, `ductus hotspots` (and `--traffic`).

use anyhow::{Context, Result, bail};
use ductus_core::settings::PasswordSettings;
use ductus_store::{Audit, AuditFilter, By, Role, Store};
use serde_json::Value;
use std::time::Duration;

pub enum TokenCommand {
    Create { name: String, role: String, permissions: Vec<String> },
    List { revoked: bool },
    Revoke { name: String },
}

pub enum LicenseCommand {
    Show { json: bool },
    Install { file: std::path::PathBuf },
}

/// `ductus license`: show the license in force, or install a file (`ductus_runtime::licensing`).
pub async fn license(database_url: &str, command: LicenseCommand) -> Result<()> {
    use ductus_runtime::licensing;
    let store = Store::connect(database_url, 2).await?;
    let status = match command {
        LicenseCommand::Show { json: true } => {
            println!("{}", serde_json::to_string_pretty(&licensing::status(&store).await?)?);
            return Ok(());
        }
        LicenseCommand::Show { json: false } => licensing::status(&store).await?,
        LicenseCommand::Install { file } => {
            let bytes = std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
            let who = os_user();
            match licensing::install(&store, &bytes, By::cli(&who)).await? {
                Ok(status) => {
                    eprintln!("installed: in force now for every engine on this database");
                    status
                }
                Err(why) => bail!("{} wasn't installed: {why}", file.display()),
            }
        }
    };
    print!("{}", describe_license(&status));
    Ok(())
}

/// The license as `ductus license` prints it.
fn describe_license(s: &ductus_runtime::licensing::LicenseStatus) -> String {
    use ductus_runtime::licensing::LicenseState;
    let day = |t: chrono::DateTime<chrono::Utc>| t.format("%Y-%m-%d").to_string();
    let mut out = format!("edition: {}\n", s.edition);
    if !s.takes_licenses {
        out += "license: none needed (the community edition has no paid features; the official build from \
                getductus.com runs the same engine and takes license files)\n";
        return out;
    }
    match (&s.license, s.state) {
        (None, LicenseState::Refused) => {
            out += &format!("license: the installed file isn't accepted: {}\n", s.refused.as_deref().unwrap_or(""))
        }
        (None, _) => {
            out += "license: none installed (paid features are off; install one with `ductus license install FILE`)\n"
        }
        (Some(l), state) => {
            let until = match (l.expires, s.days_left) {
                (Some(end), Some(days)) if days >= 0 => format!("until {} ({days} days)", day(end)),
                (Some(end), _) => format!("ended {}", day(end)),
                (None, _) => "with no end".into(),
            };
            let word = match state {
                LicenseState::Lapsed => "lapsed",
                LicenseState::Ending => "ending",
                _ => "valid",
            };
            out += &format!("license: {} for {}, {word} {until}\n", l.id, l.customer);
            let features: Vec<&str> = l.features.iter().map(String::as_str).collect();
            out += &format!("features: {}\n", if features.is_empty() { "none".into() } else { features.join(", ") });
            out += &format!("production engines: {}\n", l.production_nodes);
        }
    }
    if let (Some(at), Some(by)) = (s.installed_at, &s.installed_by) {
        out += &format!("installed: {} by {by}\n", at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M"));
    }
    if let Some(banner) = &s.banner {
        out += &format!("\n{banner}\n");
    }
    out
}

/// Who is at the keyboard, for the audit log (what the operating system says; commands run on the
/// server's own database, so whoever may do that is trusted, but the log says who it was).
pub(crate) fn os_user() -> String {
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "unknown".into())
}

pub async fn token(database_url: &str, command: TokenCommand) -> Result<()> {
    let store = Store::connect(database_url, 2).await?;
    let who = os_user();
    let by = By::cli(&who);
    match command {
        TokenCommand::Create { name, role, permissions } => {
            let role =
                Role::parse(&role).with_context(|| format!("unknown role `{role}` (viewer, operator or admin)"))?;
            let (token, secret) =
                store.create_token(&name, role, &permissions, None, &Audit::new(by, "token.create")).await?;
            println!("{secret}");
            eprintln!(
                "token `{}` ({}) created. This is the only time it's shown: keep it in a secret store.\n\
                 Use it as `Authorization: Bearer <token>`, or DUCTUS_API_TOKEN for `ductus drain`.",
                token.name,
                role.label()
            );
        }
        TokenCommand::List { revoked } => {
            let tokens = store.tokens(revoked, None).await?;
            if tokens.is_empty() {
                println!("no tokens yet: create one with `ductus token create <name> --role admin`");
            }
            let when = |t: Option<chrono::DateTime<chrono::Utc>>| {
                t.map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or("-".into())
            };
            for t in tokens {
                let revoked = t.revoked_at.map(|r| format!("  revoked {}", when(Some(r)))).unwrap_or_default();
                let extra =
                    if t.permissions.is_empty() { String::new() } else { format!("  [{}]", t.permissions.join(", ")) };
                let owner = t.owner.map(|o| format!("  of {o}")).unwrap_or_default();
                println!(
                    "{:<24} {:<9} created {}  last used {}{extra}{owner}{revoked}",
                    t.name,
                    t.role.label(),
                    when(Some(t.created_at)),
                    when(t.last_used_at)
                );
            }
        }
        TokenCommand::Revoke { name } => {
            if !store.revoke_token(&name, None, &Audit::new(by, "token.revoke")).await? {
                bail!("no live token named `{name}` (see `ductus token list`)");
            }
            println!("token `{name}` revoked: it stops working at once");
        }
    }
    Ok(())
}

pub enum UserCommand {
    Create {
        username: String,
        role: String,
        display_name: Option<String>,
        email: Option<String>,
        permissions: Vec<String>,
        password_stdin: bool,
        must_change: bool,
    },
    List,
    Set {
        username: String,
        role: Option<String>,
        permissions: Vec<String>,
    },
    Password {
        username: String,
        password_stdin: bool,
    },
    Disable {
        username: String,
        disabled: bool,
    },
    Unlock {
        username: String,
    },
    ResetSecondFactor {
        username: String,
    },
}

/// A password from stdin (one line), or asked for twice without showing it.
fn read_password(from_stdin: bool, username: &str, policy: &PasswordSettings) -> Result<String> {
    use std::io::BufRead;
    let password = if from_stdin {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line).context("reading the password from stdin")?;
        line.trim_end_matches(['\r', '\n']).to_string()
    } else {
        let first = rpassword::prompt_password("Password: ").context("reading the password")?;
        let again = rpassword::prompt_password("Again: ").context("reading the password")?;
        if first != again {
            bail!("the two passwords differ");
        }
        first
    };
    ductus_core::password::check_policy(username, &password, policy).map_err(|why| anyhow::anyhow!(why))?;
    Ok(password)
}

/// `ductus user ...`: accounts, straight in the engine's database.
pub async fn user(database_url: &str, root: &std::path::Path, command: UserCommand) -> Result<()> {
    let settings = ductus_core::settings::Settings::load(root)?;
    let policy = &settings.auth.password;
    let store = Store::connect(database_url, 2).await?;
    let who = os_user();
    let by = By::cli(&who);
    let find = |name: String| {
        let store = store.clone();
        async move {
            store.user_by_name(&name).await?.with_context(|| format!("no user named `{name}` (see `ductus user list`)"))
        }
    };
    match command {
        UserCommand::Create { username, role, display_name, email, permissions, password_stdin, must_change } => {
            let role =
                Role::parse(&role).with_context(|| format!("unknown role `{role}` (viewer, operator or admin)"))?;
            let password = read_password(password_stdin, &username, policy)?;
            let hash = ductus_core::password::hash(&password)?;
            let user = store
                .create_user(
                    &ductus_store::NewUser {
                        username: &username,
                        display_name: display_name.as_deref().unwrap_or(""),
                        email: email.as_deref().unwrap_or(""),
                        role,
                        permissions: &permissions,
                        password_hash: Some(&hash),
                        must_change_password: must_change,
                        source: "local",
                    },
                    &Audit::new(by, "user.create"),
                )
                .await?;
            println!("user `{}` ({}) created", user.username, user.role.label());
        }
        UserCommand::List => {
            let users = store.users().await?;
            if users.is_empty() {
                println!("no users yet: create one with `ductus user create <name> --role admin`");
            }
            for u in users {
                let state = if u.disabled_at.is_some() {
                    "  disabled"
                } else if u.directory_refused_at.is_some() {
                    "  refused by the directory"
                } else if u.locked_until.is_some_and(|t| t > chrono::Utc::now()) {
                    "  locked"
                } else if u.must_change_password {
                    "  must change password"
                } else {
                    ""
                };
                let second = if u.second_factor_at.is_some() { "  second factor" } else { "" };
                let extra =
                    if u.permissions.is_empty() { String::new() } else { format!("  [{}]", u.permissions.join(", ")) };
                let source = if u.source == "local" { "" } else { "  (directory)" };
                println!("{:<24} {:<9} {}{extra}{source}{second}{state}", u.username, u.role.label(), u.email);
            }
        }
        UserCommand::Set { username, role, permissions } => {
            let user = find(username).await?;
            if user.source != "local" {
                bail!(
                    "`{}` signs in with the directory: its groups there decide the role and permissions",
                    user.username
                );
            }
            let role = role
                .map(|r| Role::parse(&r).with_context(|| format!("unknown role `{r}` (viewer, operator or admin)")))
                .transpose()?;
            let change = ductus_store::UserChange {
                role,
                permissions: (!permissions.is_empty()).then_some(permissions),
                ..Default::default()
            };
            let user = store.update_user(user.id, &change, &Audit::new(by, "user.update")).await?;
            println!("user `{}` is now {} [{}]", user.username, user.role.label(), user.permissions.join(", "));
        }
        UserCommand::Password { username, password_stdin } => {
            let user = find(username).await?;
            let password = read_password(password_stdin, &user.username, policy)?;
            let hash = ductus_core::password::hash(&password)?;
            store.set_password(user.id, &hash, true, None, &Audit::new(by, "password.reset")).await?;
            println!("`{}` has a new temporary password; they must change it at their next sign-in", user.username);
        }
        UserCommand::Disable { username, disabled } => {
            let user = find(username).await?;
            let change = ductus_store::UserChange { disabled: Some(disabled), ..Default::default() };
            let action = if disabled { "user.disable" } else { "user.update" };
            let user = store.update_user(user.id, &change, &Audit::new(by, action)).await?;
            println!(
                "user `{}` {}",
                user.username,
                if disabled { "disabled: signed out, tokens stopped" } else { "enabled" }
            );
        }
        UserCommand::Unlock { username } => {
            let user = find(username).await?;
            store.unlock_user(user.id, &Audit::new(by, "user.unlock")).await?;
            println!("user `{}` can try again", user.username);
        }
        UserCommand::ResetSecondFactor { username } => {
            let user = find(username).await?;
            if !store.remove_second_factor(user.id, &Audit::new(by, "user.reset_second_factor")).await? {
                bail!("`{}` has no second factor", user.username);
            }
            let next = match settings.auth.second_factor {
                ductus_core::settings::SecondFactor::Required => {
                    "their next sign-in asks for the password, then leads them to set it up again"
                }
                ductus_core::settings::SecondFactor::Optional => "their next sign-in asks for the password only",
            };
            println!("`{}`'s second factor is removed: {next}", user.username);
        }
    }
    Ok(())
}

/// What `ductus audit export` selects (all optional).
#[derive(Default)]
pub struct AuditExport {
    pub since: Option<String>,
    pub until: Option<String>,
    pub actor: Option<String>,
    pub action: Option<String>,
    pub interface: Option<String>,
    pub message: Option<i64>,
}

/// A day (`2026-01-31`, UTC midnight) or a full RFC 3339 time.
fn parse_time(text: &str) -> Result<chrono::DateTime<chrono::Utc>> {
    let text = text.trim();
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(text) {
        return Ok(t.with_timezone(&chrono::Utc));
    }
    let day = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .with_context(|| format!("`{text}` is not a time: write 2026-01-31 or 2026-01-31T08:00:00Z"))?;
    Ok(day.and_hms_opt(0, 0, 0).expect("midnight exists").and_utc())
}

/// `ductus audit export`: the audit log as one JSON object per line, oldest first, straight from
/// the database (for a SIEM or an auditor). The export is itself logged.
pub async fn audit_export(database_url: &str, e: AuditExport) -> Result<()> {
    use std::io::Write;
    let store = Store::connect(database_url, 2).await?;
    let (from, to) = (e.since.as_deref().map(parse_time).transpose()?, e.until.as_deref().map(parse_time).transpose()?);
    let mut out = std::io::stdout().lock();
    let (mut after, mut total) = (0i64, 0u64);
    loop {
        let filter = AuditFilter {
            actor: e.actor.as_deref(),
            action: e.action.as_deref(),
            interface: e.interface.as_deref(),
            message_id: e.message,
            from,
            to,
            after: Some(after),
            limit: 5_000,
            ..AuditFilter::default()
        };
        let rows = store.audit_log(&filter).await?;
        let Some(last) = rows.last() else { break };
        after = last.id;
        for row in rows {
            writeln!(out, "{}", serde_json::to_string(&ductus_runtime::api::AuditEntry::from(row))?)?;
            total += 1;
        }
    }
    let who = os_user();
    store.record(&Audit::new(By::cli(&who), "audit.export").detail(serde_json::json!({ "rows": total }))).await?;
    eprintln!("{total} entries");
    Ok(())
}

/// Talks to a running engine's REST API.
pub struct Remote {
    base: String,
    token: String,
    client: reqwest::Client,
}

impl Remote {
    pub fn new(api: &str, token: Option<String>) -> Result<Self> {
        let token = token.filter(|t| !t.trim().is_empty()).context(
            "set DUCTUS_API_TOKEN to a token (create one on the server: `ductus token create <name> --role operator`)",
        )?;
        let client = reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?;
        Ok(Self { base: format!("{}/api/v1", api.trim_end_matches('/')), token, client })
    }

    /// `GET path` (under `/api/v1`), its JSON.
    pub async fn get(&self, path: &str) -> Result<Value> {
        self.call(reqwest::Method::GET, path, None).await
    }

    /// `GET path?query` (the values encoded), its JSON.
    pub async fn get_with(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.send(self.client.get(format!("{}{path}", self.base)).query(query)).await
    }

    /// Every page of a paged list (`limit`, `before` → `next_before`): the first page whole
    /// (its counts and other fields), with `list` holding every page's items.
    pub async fn every(&self, path: &str, query: &[(&str, &str)], list: &str) -> Result<Value> {
        let (mut first, mut before) = (None::<Value>, None::<String>);
        loop {
            let mut asked = query.to_vec();
            asked.push(("limit", "1000"));
            asked.extend(before.as_deref().map(|b| ("before", b)));
            let page = self.get_with(path, &asked).await?;
            before = page["next_before"].as_str().map(String::from);
            match &mut first {
                None => first = Some(page),
                Some(first) => {
                    let more = page[list].as_array().cloned().unwrap_or_default();
                    if let Some(items) = first[list].as_array_mut() {
                        items.extend(more);
                    }
                }
            }
            if before.is_none() {
                return Ok(first.unwrap_or(Value::Null));
            }
        }
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value> {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        if let Some(body) = body {
            request = request.json(&body);
        }
        self.send(request).await
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Value> {
        let request = request.bearer_auth(&self.token);
        let response = request.send().await.with_context(|| {
            format!("can't reach the engine's API at {} (is it running? `api.listen` in ductus.yaml)", self.base)
        })?;
        let status = response.status();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            bail!("{}: {}", status, body["error"].as_str().unwrap_or("no details"));
        }
        Ok(body)
    }
}

/// Each interface's and destination's state from the running engine (`ductus status`).
pub async fn health(remote: &Remote) -> Result<String> {
    // Every interface, by name: the name order's cursor can't skip one whose health changes.
    let all = remote.every("/interfaces", &[("sort", "name")], "interfaces").await?;
    Ok(health_text(&all["interfaces"]))
}

/// `GET /interfaces`' interfaces as `ductus status` prints them.
fn health_text(interfaces: &Value) -> String {
    let mut out = String::new();
    for i in interfaces.as_array().into_iter().flatten() {
        let text = |v: &Value| v["health"]["summary"].as_str().unwrap_or("?").to_string();
        out += &format!("{:<20} {}\n", i["name"].as_str().unwrap_or("?"), text(i));
        // Its code's isolate keeps more each hour (`memory`: none while it doesn't).
        if let Some(memory) = i["memory"].as_str() {
            out += &format!("{:<20} {memory}\n", "  ! memory");
        }
        // A `source: link` interface whose senders were asked to hold their messages.
        let p = &i["link_paused"];
        if p.is_object() {
            let until = match p["until"].is_null() {
                true => " (until resumed)".to_string(),
                false => format!(" until {}", local_time(&p["until"])),
            };
            let reason = p["reason"].as_str().map(|r| format!(": {r}")).unwrap_or_else(|| " (no reason yet)".into());
            let by = p["by"].as_str().unwrap_or("?");
            out += &format!("{:<20} paused by {by}{until}{reason}; sending engines hold their messages\n", "  ‖ links");
        }
        // Its own `console` level for a while (`ductus console`).
        let c = &i["console"];
        if c.is_object() {
            let (level, by) = (c["level"].as_str().unwrap_or("?"), c["by"].as_str().unwrap_or("?"));
            out += &format!("{:<20} {level} until {} (by {by})\n", "  ! console", local_time(&c["until"]));
        }
        for d in i["destinations"].as_array().into_iter().flatten() {
            out += &format!("{:<20} {}\n", format!("  → {}", d["name"].as_str().unwrap_or("?")), text(d));
            // Keys paused for it: how many, not which (keys are usually MRNs; the console lists
            // them for whoever may read payloads).
            match d["paused_keys"].as_u64().unwrap_or(0) {
                0 => {}
                1 => out += &format!("{:<20} 1 key paused: its messages wait; the other keys go on\n", "    ‖ keys"),
                n => {
                    out += &format!("{:<20} {n} keys paused: their messages wait; the other keys go on\n", "    ‖ keys")
                }
            }
        }
    }
    out
}

fn describe(drain: &Value) -> String {
    let pending = drain["pending"].as_i64().unwrap_or(0);
    let waiting: Vec<&str> = drain["waiting_for"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    match drain["state"].as_str().unwrap_or("?") {
        "draining" if waiting.is_empty() => format!("draining: {pending} pending"),
        "draining" => format!("draining: {pending} pending ({})", waiting.join(", ")),
        state => state.to_string(),
    }
}

/// `ductus drain`: stop taking messages; with `wait`, until nothing is pending.
pub async fn drain(remote: Remote, stop: bool, wait: bool) -> Result<()> {
    let mut status = remote.call(reqwest::Method::POST, "/drain", Some(serde_json::json!({ "stop": stop }))).await?;
    println!(
        "not taking new messages; delivering what's stored{}",
        if stop { " (the engine exits once drained)" } else { "" }
    );
    let mut last = describe(&status);
    println!("{last}");
    if !wait {
        if status["state"] != "drained" {
            println!("(`ductus drain --wait` waits until drained; `ductus resume` takes messages again)");
        }
        return Ok(());
    }
    while status["state"] != "drained" {
        tokio::time::sleep(Duration::from_secs(1)).await;
        status = match remote.call(reqwest::Method::GET, "/drain", None).await {
            Ok(s) => s,
            // With `stop`, the engine exits once drained: its API going away is the end.
            Err(_) if stop => {
                println!("drained; the engine has stopped");
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let now = describe(&status);
        if now != last {
            println!("{now}");
            last = now;
        }
    }
    Ok(())
}

/// `ductus resume`: take messages again.
pub async fn resume(remote: Remote) -> Result<()> {
    let status = remote.call(reqwest::Method::DELETE, "/drain", None).await?;
    println!("{}: taking new messages", status["state"].as_str().unwrap_or("?"));
    Ok(())
}

/// The API path of a destination's pause: the one named, or the interface's only destination
/// (asked of the engine; with several, refused with their names).
async fn pause_path(remote: &Remote, interface: &str, destination: Option<&str>) -> Result<(String, String)> {
    let destination = match destination {
        Some(d) => d.to_string(),
        None => {
            let detail =
                remote.call(reqwest::Method::GET, &format!("/interfaces/{}", urlencoding(interface)), None).await?;
            let names: Vec<&str> =
                detail["destinations"].as_array().into_iter().flatten().filter_map(|d| d["name"].as_str()).collect();
            match names.as_slice() {
                [only] => only.to_string(),
                [] => bail!("`{interface}` has no destinations (it answers HTTP requests itself)"),
                several => bail!("`{interface}` has several destinations: name one ({})", several.join(", ")),
            }
        }
    };
    let path = format!("/interfaces/{}/destinations/{}/pause", urlencoding(interface), urlencoding(&destination));
    Ok((path, destination))
}

/// "`adt` destination `lab`".
fn destination_label(status: &Value) -> String {
    let (interface, destination) = (status["interface"].as_str().unwrap_or("?"), status["destination"].as_str());
    format!("`{interface}` destination `{}`", destination.unwrap_or("?"))
}

fn local_time(value: &Value) -> String {
    value
        .as_str()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "?".into())
}

/// `ductus pause <interface> [destination] [--reason]`.
pub async fn pause(remote: Remote, interface: &str, destination: Option<&str>, reason: Option<&str>) -> Result<()> {
    let body = serde_json::json!({ "reason": reason });
    let (path, destination) = pause_path(&remote, interface, destination).await?;
    let status = remote.call(reqwest::Method::POST, &path, Some(body)).await?;
    let paused = &status["paused"];
    let pending = status["pending"].as_i64().unwrap_or(0);
    println!(
        "{} paused by {} at {}: nothing is sent until `ductus resume {interface} {destination}` ({pending} waiting)",
        destination_label(&status),
        paused["by"].as_str().unwrap_or("?"),
        local_time(&paused["at"]),
    );
    match paused["reason"].as_str() {
        Some(reason) => println!("reason: {reason}"),
        None => println!(
            "no reason yet: add one when you can with `ductus pause {interface} {destination} --reason \"...\"`"
        ),
    }
    Ok(())
}

/// `ductus resume <interface> [destination]`: end a destination's pause.
pub async fn unpause(remote: Remote, interface: &str, destination: Option<&str>) -> Result<()> {
    let (path, _) = pause_path(&remote, interface, destination).await?;
    let status = remote.call(reqwest::Method::DELETE, &path, None).await?;
    let pending = status["pending"].as_i64().unwrap_or(0);
    match status["paused"].as_object() {
        Some(_) => println!(
            "{} resumed (paused since {}): sending {pending} waiting, in order",
            destination_label(&status),
            local_time(&status["paused"]["at"])
        ),
        None => println!("{} wasn't paused ({pending} waiting)", destination_label(&status)),
    }
    Ok(())
}

/// `ductus pause <interface> [destination] --key`'s options.
pub struct KeyPause<'a> {
    pub key: &'a str,
    pub quarantine: bool,
    pub reason: Option<&'a str>,
    /// A duration from now (`2h`) or a time (RFC 3339).
    pub until: Option<&'a str>,
}

/// `ductus pause <interface> [destination] --key K [--quarantine] [--until] [--reason]`: hold (or
/// quarantine) one ordering key's messages for a destination.
pub async fn pause_key(remote: Remote, interface: &str, destination: Option<&str>, pause: KeyPause<'_>) -> Result<()> {
    let until = pause.until.map(link_until).transpose()?;
    let body =
        serde_json::json!({ "key": pause.key, "quarantine": pause.quarantine, "reason": pause.reason, "until": until });
    let (path, destination) = pause_path(&remote, interface, destination).await?;
    let path = format!("{}/keys/pause", path.strip_suffix("/pause").unwrap_or(&path));
    let status = remote.call(reqwest::Method::POST, &path, Some(body)).await?;
    let paused = &status["paused"];
    let key = pause.key;
    let what = match pause.quarantine {
        true => "quarantined",
        false => "held, to be sent in order when it's resumed",
    };
    let ends = match paused["until"].is_null() {
        true => format!("until `ductus resume {interface} {destination} --key {key}`"),
        false => {
            format!("until {} (or `ductus resume {interface} {destination} --key {key}`)", local_time(&paused["until"]))
        }
    };
    println!("{} key `{key}` paused: its messages are {what}, {ends}; other keys go on", destination_label(&status));
    if let Some(reason) = paused["reason"].as_str() {
        println!("reason: {reason}");
    }
    Ok(())
}

/// `ductus resend`'s request.
pub struct PeriodResend<'a> {
    pub since: chrono::DateTime<chrono::Utc>,
    pub until: chrono::DateTime<chrono::Utc>,
    /// `quarantined`, `missing` or `all`.
    pub which: &'a str,
    pub key: Option<&'a str>,
    pub dry_run: bool,
    pub reason: Option<&'a str>,
}

/// What a period resend's counts say, by what each delivery was: `5 quarantined, 2 with no
/// delivery`.
fn resend_counts(counts: &Value) -> String {
    let parts: Vec<String> =
        [("quarantined", "quarantined"), ("filtered", "filtered"), ("sent", "sent"), ("none", "with no delivery")]
            .iter()
            .filter_map(|(field, text)| counts[*field].as_u64().filter(|n| *n > 0).map(|n| format!("{n} {text}")))
            .collect();
    parts.join(", ")
}

/// `ductus resend <interface> [destination] --since ...`: counts first (a dry run), then sends.
pub async fn resend_period(
    remote: Remote,
    interface: &str,
    destination: Option<&str>,
    r: PeriodResend<'_>,
) -> Result<()> {
    let (path, destination) = pause_path(&remote, interface, destination).await?;
    let path = format!("{}/resend", path.strip_suffix("/pause").unwrap_or(&path));
    let body = |dry_run: bool| {
        serde_json::json!({
            "since": r.since, "until": r.until, "which": r.which, "key": r.key, "dry_run": dry_run, "reason": r.reason,
        })
    };
    let preview = remote.call(reqwest::Method::POST, &path, Some(body(true))).await?;
    let messages = preview["messages"].as_u64().unwrap_or(0);
    let limit = preview["limit"].as_u64().unwrap_or(100_000);
    let period = format!("received {} to {}", local_time(&preview["since"]), local_time(&preview["until"]));
    let key = if r.key.is_some() { " of that key" } else { "" };
    if messages == 0 {
        println!("`{interface}` destination `{destination}`: nothing to send again ({}){key}, {period}", r.which);
        return Ok(());
    }
    println!(
        "`{interface}` destination `{destination}`: {messages} messages{key} to send again ({}), {period}: {}",
        r.which,
        resend_counts(&preview)
    );
    if messages > limit {
        bail!("at most {limit} messages per resend: split the period with --until (nothing was sent)");
    }
    if r.dry_run {
        println!("nothing sent (--dry-run)");
        return Ok(());
    }
    let done = remote.call(reqwest::Method::POST, &path, Some(body(false))).await?;
    println!(
        "sent {} messages again: each goes ahead of what waits in its lane ({})",
        done["messages"].as_u64().unwrap_or(0),
        resend_counts(&done)
    );
    Ok(())
}

/// `ductus resume <interface> [destination] --key K`: what the key's pause held is sent first.
pub async fn resume_key(remote: Remote, interface: &str, destination: Option<&str>, key: &str) -> Result<()> {
    let (path, _) = pause_path(&remote, interface, destination).await?;
    let path = format!("{}/keys/pause?key={}", path.strip_suffix("/pause").unwrap_or(&path), urlencoding(key));
    let status = remote.call(reqwest::Method::DELETE, &path, None).await?;
    let resumed = status["resumed"].as_u64().unwrap_or(0);
    match status["paused"].as_object() {
        Some(_) => println!(
            "{} key `{key}` resumed (paused since {}): sending the {resumed} it held first, in order",
            destination_label(&status),
            local_time(&status["paused"]["at"])
        ),
        None => println!("{} key `{key}` wasn't paused", destination_label(&status)),
    }
    Ok(())
}

/// `ductus pause <interface> --link [--until] [--reason]`: a `source: link` interface's sending
/// engines hold their messages. `until`: a duration from now (`2h`) or a time (RFC 3339).
pub async fn pause_link(remote: Remote, interface: &str, until: Option<&str>, reason: Option<&str>) -> Result<()> {
    let until = until.map(link_until).transpose()?;
    let body = serde_json::json!({ "reason": reason, "until": until });
    let path = format!("/interfaces/{}/link/pause", urlencoding(interface));
    let status = remote.call(reqwest::Method::POST, &path, Some(body)).await?;
    let paused = &status["paused"];
    let ends = match paused["until"].is_null() {
        true => format!("until `ductus resume {interface} --link`"),
        false => format!("until {} (or `ductus resume {interface} --link`)", local_time(&paused["until"])),
    };
    println!(
        "`{interface}`'s links paused by {} at {}: its sending engines hold their messages {ends}",
        paused["by"].as_str().unwrap_or("?"),
        local_time(&paused["at"]),
    );
    match paused["reason"].as_str() {
        Some(reason) => println!("reason (shown on their destination's page): {reason}"),
        None => println!(
            "no reason yet: their pages say \"no reason given yet\"; add one with `ductus pause {interface} --link --reason \"...\"`"
        ),
    }
    Ok(())
}

/// `--until`: a duration from now (`90m`, `2h`) or a time (`2026-12-03T02:30:00Z`), as RFC 3339.
fn link_until(text: &str) -> Result<String> {
    let at = match ductus_core::config::parse_duration(text) {
        Ok(d) => chrono::Utc::now() + chrono::Duration::from_std(d)?,
        Err(_) => chrono::DateTime::parse_from_rfc3339(text.trim())
            .map(|t| t.to_utc())
            .with_context(|| format!("--until `{text}`: a duration like 2h, or a time like 2026-12-03T02:30:00Z"))?,
    };
    Ok(at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

/// `ductus resume <interface> --link`: its sending engines send again.
pub async fn resume_link(remote: Remote, interface: &str) -> Result<()> {
    let path = format!("/interfaces/{}/link/pause", urlencoding(interface));
    let status = remote.call(reqwest::Method::DELETE, &path, None).await?;
    match status["paused"].as_object() {
        Some(_) => println!(
            "`{interface}`'s links resumed (paused since {}): its sending engines send their backlog, in order",
            local_time(&status["paused"]["at"])
        ),
        None => println!("`{interface}`'s links weren't paused"),
    }
    Ok(())
}

/// `ductus console <interface> <level> [--for] [--reason]`, or `--end`.
pub async fn console(
    remote: Remote,
    interface: &str,
    level: Option<&str>,
    lasting: &str,
    reason: Option<&str>,
) -> Result<()> {
    let path = format!("/interfaces/{}/console", urlencoding(interface));
    let Some(level) = level else {
        let status = remote.call(reqwest::Method::DELETE, &path, None).await?;
        let environment = status["environment"].as_str().unwrap_or("?");
        match status["console"]["level"].as_str() {
            Some(was) => {
                println!("`{interface}`'s console level is the environment's again: {environment} (was {was})")
            }
            None => println!("`{interface}` had no console level of its own: the environment's is {environment}"),
        }
        return Ok(());
    };
    let lasting = ductus_core::config::parse_duration(lasting)
        .map_err(|e| anyhow::anyhow!("--for `{lasting}`: a duration like 15m or 2h ({e})"))?;
    // Rounded up: `--for 90s` is two minutes, never none.
    let body = serde_json::json!({ "level": level, "minutes": lasting.as_secs().div_ceil(60), "reason": reason });
    let status = remote.call(reqwest::Method::POST, &path, Some(body)).await?;
    println!(
        "`{interface}`'s console level is {level} until {}, then {} again (or now: `ductus console {interface} --end`)",
        local_time(&status["console"]["until"]),
        status["environment"].as_str().unwrap_or("?"),
    );
    if level == "debug" {
        println!("its code's lines and errors go to the engine's log in full: they can hold patient data");
    }
    Ok(())
}

/// One interface's retention, as `GET /retention` describes it.
fn retention_line(i: &Value) -> String {
    // The API gives days; retention is written in weeks.
    let weeks = |v: &Value| match v.as_i64() {
        Some(d) if d % 7 == 0 => format!("{}w", d / 7),
        Some(d) => format!("{d}d"),
        None => "?".into(),
    };
    let mut line = format!("{:<28} {}", i["name"].as_str().unwrap_or("?"), weeks(&i["days"]));
    if let Some(change) = i["change"].as_object() {
        let left =
            change.get("rows_left").and_then(Value::as_i64).map(|n| format!(", {n} messages left")).unwrap_or_default();
        line += &format!("  changing from {}{left}", weeks(&change["from"]));
    }
    if !i["waiting"].is_null() {
        let waiting = weeks(&i["waiting"]);
        if i["needs_confirmation"].as_bool() == Some(true) {
            let deletes = i["would_delete"].as_i64().map(|n| format!(", deletes {n} messages")).unwrap_or_default();
            line += &format!(
                "  configured {waiting}{deletes}: needs `ductus retention confirm {}`",
                i["name"].as_str().unwrap_or("?")
            );
        } else {
            line += &format!("  configured {waiting}: waits for the running change");
        }
    }
    if let Some(a) = i["archive"].as_object().filter(|a| a.get("enabled").and_then(Value::as_bool) == Some(true)) {
        line += &format!("  {}", archive_words(a));
    }
    line
}

/// An interface's archive, as `GET /retention` describes it: `archived: 1,204 messages, 1.7 MB as
/// received in 410 KB (4.2x), through 5 min ago; kept: payloads 1y, index 7y`.
fn archive_words(a: &serde_json::Map<String, Value>) -> String {
    let n = |k: &str| a.get(k).and_then(Value::as_i64).unwrap_or(0);
    let ratio = if n("stored_bytes") > 0 {
        format!(" ({:.1}x)", n("raw_bytes") as f64 / n("stored_bytes") as f64)
    } else {
        String::new()
    };
    let through = match a.get("behind_s").and_then(Value::as_i64) {
        Some(s) if s < 120 => ", through now".to_string(),
        Some(s) if s < 7200 => format!(", through {} min ago", s / 60),
        Some(s) => format!(", through {} h ago (catching up, or no engine archives it)", s / 3600),
        None => ", not started yet".to_string(),
    };
    let waiting = match n("waiting") {
        0 => String::new(),
        w => format!("; {w} waiting for a destination"),
    };
    let text = |k: &str| a.get(k).and_then(Value::as_str);
    let windows = match text("windows") {
        Some("payloads forever, index forever") | None => String::new(),
        Some(w) => format!("; kept: {w}"),
    };
    let confirm = match text("windows_waiting") {
        Some(w) => format!("; configured {w}: needs `ductus retention confirm`"),
        None => String::new(),
    };
    let cold = match (n("cold_segments"), text("cold")) {
        (0, None) => String::new(),
        (0, Some(c)) => format!("; cold tier: {c}, none moved yet"),
        (s, c) => format!(
            "; cold tier: {s} of {} segments, {}{}",
            n("segments"),
            size(n("cold_bytes")),
            c.map(|c| format!(" ({c})")).unwrap_or_default()
        ),
    };
    let locks = &a["locked"];
    let locked = match locks["segments"].as_i64() {
        Some(s) if s > 0 => format!(
            "; {s} locked, the first until {}, the last until {}",
            local_time(&locks["first_release"]),
            local_time(&locks["last_release"])
        ),
        _ => String::new(),
    };
    format!(
        "archived: {} messages, {} as received in {}{ratio}{through}{waiting}{windows}{confirm}{cold}{locked}",
        n("messages"),
        size(n("raw_bytes")),
        size(n("stored_bytes"))
    )
}

/// `ductus retention`: each interface's retention and what's in progress.
pub async fn retention(remote: Remote) -> Result<()> {
    let report = remote.every("/retention", &[], "interfaces").await?;
    for i in report["interfaces"].as_array().into_iter().flatten() {
        println!("{}", retention_line(i));
    }
    let kept = report["kept"].as_array().cloned().unwrap_or_default();
    if !kept.is_empty() {
        println!(
            "
expired partitions kept:"
        );
    }
    for h in &kept {
        let mut why = Vec::new();
        for (what, key) in [("pending", "pending"), ("quarantined", "quarantined")] {
            if let Some(n) = h[key].as_i64().filter(|n| *n > 0) {
                why.push(format!("{n} {what}"));
            }
        }
        let kept: Vec<&str> = h["kept_for"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !kept.is_empty() {
            why.push(format!("kept longer by {}", kept.join(", ")));
        }
        let archiving: Vec<&str> = h["archiving"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !archiving.is_empty() {
            why.push(format!("not archived yet for {}", archiving.join(", ")));
        }
        println!("  {}: {}", h["partition"].as_str().unwrap_or("?"), why.join("; "));
    }
    let held = &report["held"];
    let count = |v: &Value, key: &str| v[key].as_i64().unwrap_or(0);
    if count(held, "messages") > 0 {
        println!(
            "\nheld area (messages past their retention that someone still needs): {} pending, {} quarantined, {} in all, {}",
            count(held, "pending"),
            count(held, "quarantined"),
            count(held, "messages"),
            size(count(held, "bytes")),
        );
        for m in held["months"].as_array().into_iter().flatten() {
            println!(
                "  {}: {} pending, {} quarantined, {} in all, {}",
                m["month"].as_str().unwrap_or("?"),
                count(m, "pending"),
                count(m, "quarantined"),
                count(m, "messages"),
                size(count(m, "bytes")),
            );
        }
        for i in held["interfaces"].as_array().into_iter().flatten() {
            println!(
                "  {:<28} {} pending, {} quarantined",
                i["name"].as_str().unwrap_or("?"),
                count(i, "pending"),
                count(i, "quarantined")
            );
        }
    }
    let deletes = &report["cold_deletes"];
    if count(deletes, "objects") > 0 {
        println!(
            "\ncold tier: {} objects of purged segments waiting to be deleted from their store, the oldest since {}{}",
            count(deletes, "objects"),
            local_time(&deletes["oldest"]),
            deletes["last_error"].as_str().map(|e| format!("; the last try failed: {e}")).unwrap_or_default()
        );
    }
    let upcoming = remote.get("/retention/upcoming").await?;
    for line in upcoming_lines(&upcoming) {
        println!("{line}");
    }
    Ok(())
}

/// The next days' drops and purges (`GET /retention/upcoming`), as `ductus retention` ends.
fn upcoming_lines(u: &Value) -> Vec<String> {
    let n = |v: &Value, key: &str| v[key].as_i64().unwrap_or(0);
    let s = |v: &Value, key: &str| v[key].as_str().unwrap_or("?").to_string();
    let mut lines = vec![format!("\nin the next {} days:", n(u, "days"))];
    let drops = u["drops"].as_array().cloned().unwrap_or_default();
    for d in &drops {
        let counted: Vec<String> = d["interfaces"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| format!("{} {}", s(i, "interface"), n(i, "messages")))
            .collect();
        let behind: Vec<&str> =
            d["archive_behind"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        lines.push(format!(
            "  {} drops {} ({}-day tier, {} to {}): {}, {}{}{}",
            s(d, "drops_on"),
            s(d, "partition"),
            n(d, "tier"),
            s(d, "from"),
            s(d, "until"),
            d["rows_estimate"].as_i64().map_or("rows not counted yet".into(), |r| format!("about {r} rows")),
            size(n(d, "bytes")),
            if counted.is_empty() { String::new() } else { format!("; counted: {}", counted.join(", ")) },
            if behind.is_empty() { String::new() } else { format!("; waits for the archive of {}", behind.join(", ")) },
        ));
    }
    let archives = u["archives"].as_array().cloned().unwrap_or_default();
    for a in &archives {
        let days = a["days"].as_array().cloned().unwrap_or_default();
        let (p, pb, i) = days
            .iter()
            .fold((0, 0, 0), |(p, pb, i), d| (p + n(d, "payloads"), pb + n(d, "payload_bytes"), i + n(d, "index")));
        let status = if a["status_rules"].as_bool() == Some(true) { " (rules by status counted as sent)" } else { "" };
        lines.push(format!(
            "  archive of {} ({}): about {p} payloads ({}) and {i} index rows go{status}",
            s(a, "interface"),
            s(a, "windows"),
            size(pb)
        ));
    }
    if drops.is_empty() && archives.is_empty() {
        lines.push("  nothing drops or is purged".into());
    }
    if let Some(since) = u["counted_since"].as_str() {
        lines.push(format!("  (messages counted since {since})"));
    }
    lines
}

/// `ductus storage`: what each interface stores, by type, and where the stores are heading.
pub async fn storage(remote: Remote, json: bool) -> Result<()> {
    let r = remote.get("/storage").await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    for line in storage_lines(&r) {
        println!("{line}");
    }
    Ok(())
}

fn storage_lines(r: &Value) -> Vec<String> {
    let f = |v: &Value, key: &str| v[key].as_f64().unwrap_or(0.0);
    let n = |v: &Value, key: &str| v[key].as_i64().unwrap_or(0);
    let per_day = |v: &Value| {
        let m = f(v, "messages");
        let m = if m > 0.0 && m < 10.0 { format!("{m:.1}") } else { format!("{m:.0}") };
        format!("{m}/day, {}/day", size(f(v, "bytes") as i64))
    };
    let so_far = |v: &Value| format!("{:.0}, {}", f(v, "messages"), size(f(v, "bytes") as i64));
    let mut lines = Vec::new();
    match r["counted_since"].as_str() {
        Some(since) => lines.push(format!("counted since {since}")),
        None => lines.push("nothing counted yet: counts start when 1.3.5 first stores a message".into()),
    }
    for i in r["interfaces"].as_array().into_iter().flatten() {
        let kept = i["retention_days"].as_i64().map_or(String::new(), |d| format!(", kept {d} days"));
        lines.push(format!(
            "{}: today {}; last 7 days {}; last 28 days {}{kept}; hot store at this rate {}",
            i["name"].as_str().unwrap_or("?"),
            so_far(&i["today"]),
            per_day(&i["last_7_days"]),
            per_day(&i["last_28_days"]),
            size(n(i, "hot_steady_bytes"))
        ));
        for t in i["types"].as_array().into_iter().flatten() {
            let name = t["message_type"].as_str().filter(|t| !t.is_empty()).unwrap_or("(not HL7 v2)");
            lines.push(format!(
                "  {name:<16} today {}; {}; {}",
                so_far(&t["today"]),
                per_day(&t["last_7_days"]),
                per_day(&t["last_28_days"])
            ));
        }
    }
    let hot = &r["hot_store"];
    let (ratio, steady) = match (hot["ratio"].as_f64(), hot["ratio_from"].as_str()) {
        (Some(x), _) => (format!(", {x:.1}× what it holds as received"), ""),
        (None, Some(from)) => {
            (format!(" (what a message takes on disk is known from {from})"), " as received, more on disk")
        }
        (None, None) => (String::new(), ""),
    };
    lines.push(format!(
        "hot store: {} on disk{ratio}; at the last 7 days' rate it settles at {}{steady}",
        size(n(hot, "bytes_on_disk")),
        size(n(hot, "steady_bytes"))
    ));
    for a in r["archives"].as_array().into_iter().flatten() {
        let window = a["payload_days"].as_i64().map_or("payloads forever".into(), |d| format!("payloads {d} days"));
        lines.push(format!(
            "archive of {}: {} stored ({} as received), {}/day; in 30 days {}, 90 days {}, a year {} ({window})",
            a["interface"].as_str().unwrap_or("?"),
            size(n(a, "stored_bytes")),
            size(n(a, "raw_bytes")),
            size(f(a, "stored_per_day") as i64),
            size(n(a, "in_30_days")),
            size(n(a, "in_90_days")),
            size(n(a, "in_365_days"))
        ));
    }
    lines
}

/// `ductus hotspots <interface> --traffic`: where its latest messages went, by lane, worker, key
/// and cluster member (1.2.7).
pub async fn traffic(remote: Remote, interface: &str, lanes: Option<usize>, last: Option<usize>) -> Result<()> {
    let last = last.map(|n| n.to_string());
    let query: Vec<(&str, &str)> = last.as_deref().map(|n| ("last", n)).into_iter().collect();
    let t = remote.get_with(&format!("/interfaces/{}/traffic", urlencoding(interface)), &query).await?;
    let int = |v: &Value| v.as_u64().unwrap_or(0);
    let percent = |v: &Value| format!("{:.0}%", v.as_f64().unwrap_or(0.0) * 100.0);
    let list = |key: &str| t[key].as_array().cloned().unwrap_or_default();
    println!("{interface}: {}", t["summary"].as_str().unwrap_or("?"));
    if int(&t["seen"]) == 0 || !t["keyed"].as_bool().unwrap_or(false) {
        return Ok(());
    }
    let (all, shown) = (list("lanes"), lanes.unwrap_or(10));
    let clustered = !list("members").is_empty();
    println!(
        "  {:<14} {:<7} {:>9} {:>6}{}",
        "lane",
        "worker",
        "messages",
        "share",
        if clustered { "  read by" } else { "" }
    );
    for l in all.iter().take(shown) {
        let worker = l["worker"].as_u64().map_or_else(|| "none".into(), |w| w.to_string());
        let reader =
            if clustered { format!("  {}", l["reader"].as_str().unwrap_or("nobody yet")) } else { String::new() };
        let name = l["name"].as_str().unwrap_or("?");
        println!("  {name:<14} {worker:<7} {:>9} {:>6}{reader}", int(&l["messages"]), percent(&l["share"]));
    }
    if all.len() > shown {
        println!("  ({} more lanes got messages: --lanes N lists more)", all.len() - shown);
    }
    if int(&t["workers_total"]) > 1 {
        println!("  {:<14} {:>9} {:>6}", "worker", "messages", "share");
        for w in list("workers") {
            println!("  {:<14} {:>9} {:>6}", int(&w["worker"]), int(&w["messages"]), percent(&w["share"]));
        }
    }
    let keys = list("keys");
    if !keys.is_empty() {
        let hidden = t["keys_hidden"].as_bool().unwrap_or(false);
        println!("  {:<24} {:<14} {:>9} {:>6}", "key", "lane", "messages", "share");
        for k in &keys {
            let lane = all
                .iter()
                .find(|l| l["lane"] == k["lane"])
                .and_then(|l| l["name"].as_str())
                .map_or_else(|| format!("lane {}", k["lane"]), str::to_string);
            let key = k["key"].as_str().unwrap_or("(hidden)");
            println!("  {key:<24} {lane:<14} {:>9} {:>6}", int(&k["messages"]), percent(&k["share"]));
        }
        if hidden {
            println!(
                "  (keys hidden: they're usually patient identifiers, and this token lacks the `payloads` permission)"
            );
        }
    }
    if clustered {
        println!("  {:<24} {:<20} {:>6} {:>9} {:>6}", "member", "host", "lanes", "messages", "share");
        for m in list("members") {
            println!(
                "  {:<24} {:<20} {:>6} {:>9} {:>6}",
                m["member"].as_str().unwrap_or("?"),
                m["host"].as_str().unwrap_or("?"),
                int(&m["lanes"]),
                int(&m["messages"]),
                percent(&m["share"])
            );
        }
    }
    Ok(())
}

/// `ductus search`'s terms, as given.
pub struct SearchTerms {
    pub key: Option<String>,
    pub control_id: Option<String>,
    pub text: Option<String>,
    pub message_type: Option<String>,
    pub interface: Option<String>,
    pub status: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub limit: Option<u32>,
}

/// A date (`2026-11-01`) as midnight UTC; a time as given.
pub(crate) fn search_time(at: &str) -> String {
    match at.len() == 10 && at.as_bytes()[4] == b'-' {
        true => format!("{at}T00:00:00Z"),
        false => at.to_string(),
    }
}

/// `ductus archive replay`'s request.
pub struct ArchiveReplay {
    pub interface: String,
    pub from: String,
    pub to: String,
    pub key: Option<String>,
    pub control_id: Option<String>,
    pub message_type: Option<String>,
    pub status: Option<String>,
    pub to_interface: Option<String>,
    pub destinations: Vec<String>,
    pub skip_replayed: bool,
    pub dry_run: bool,
    pub reason: Option<String>,
}

/// `ductus archive replay`: what would go (always printed first), then, unless `--dry-run`, the
/// replay. A community engine has no such operation (404): said in words.
pub async fn archive_replay(remote: Remote, r: &ArchiveReplay) -> Result<()> {
    if !r.dry_run && r.reason.as_deref().is_none_or(|s| s.trim().is_empty()) {
        bail!("say why with --reason (a replay is kept in the audit log), or count with --dry-run");
    }
    let body = |dry_run: bool| {
        serde_json::json!({
            "interface": r.interface, "from": search_time(&r.from), "to": search_time(&r.to), "key": r.key,
            "control_id": r.control_id, "type": r.message_type, "status": r.status, "to_interface": r.to_interface,
            "destinations": (!r.destinations.is_empty()).then_some(&r.destinations), "skip_replayed": r.skip_replayed,
            "dry_run": dry_run, "reason": r.reason,
        })
    };
    let community = |e: anyhow::Error| match e.to_string().starts_with("404") {
        true => anyhow::anyhow!(
            "this engine can't replay from the archive: that's the official build's (its own `ductus search` still \
             finds and reads archived messages)"
        ),
        false => e,
    };
    let preview = remote.call(reqwest::Method::POST, "/archive/replay", Some(body(true))).await.map_err(community)?;
    println!("{}", replay_preview(&preview));
    let messages = preview["messages"].as_u64().unwrap_or(0);
    if messages == 0 {
        println!("nothing to replay");
        return Ok(());
    }
    if r.dry_run {
        println!("nothing queued (--dry-run)");
        return Ok(());
    }
    let done = remote.call(reqwest::Method::POST, "/archive/replay", Some(body(false))).await.map_err(community)?;
    let queued = done["queued"].as_u64().unwrap_or(0);
    let ids = match (done["first_id"].as_i64(), done["last_id"].as_i64()) {
        (Some(first), Some(last)) if first != last => format!(" (ids {first} to {last})"),
        (Some(id), _) => format!(" (id {id})"),
        _ => String::new(),
    };
    println!(
        "queued {queued} new messages{ids} into `{}`, at the back of their lanes",
        done["to_interface"].as_str().unwrap_or("?")
    );
    let late = &done["skipped"];
    let unreadable = late["key_unreadable"].as_u64().unwrap_or(0);
    if unreadable > 0 {
        println!("  {unreadable} not queued: a key function failed on them (the engine's log names each)");
    }
    Ok(())
}

/// What a replay's dry run says: how many, from when, where to, and what's left out and why.
fn replay_preview(p: &Value) -> String {
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let to = p["to_interface"].as_str().unwrap_or("?");
    let destinations: Vec<&str> =
        p["destinations"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let mut out = format!(
        "{} archived messages to replay into `{to}` ({}), {} found",
        n(&p["messages"]),
        match destinations.as_slice() {
            [] => "no destinations".to_string(),
            [one] => format!("destination `{one}`"),
            many => format!("destinations {}", many.iter().map(|d| format!("`{d}`")).collect::<Vec<_>>().join(", ")),
        },
        n(&p["found"])
    );
    if p["first"].is_string() && p["last"].is_string() {
        out += &format!(", received {} to {}", local_time(&p["first"]), local_time(&p["last"]));
    }
    let months: Vec<String> =
        p["months"].as_object().into_iter().flatten().map(|(month, count)| format!("{month}: {}", n(count))).collect();
    if months.len() > 1 {
        out += &format!("\n  by month: {}", months.join(", "));
    }
    let s = &p["skipped"];
    let skipped: Vec<String> = [
        (n(&s["hot"]), "still in the hot store (resend those: `ductus resend`)"),
        (n(&s["no_payload"]), "past their payload window (only their index is kept)"),
        (n(&s["replayed"]), "replayed before (--skip-replayed)"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, why)| format!("{count} {why}"))
    .collect();
    if !skipped.is_empty() {
        out += &format!("\n  left out: {}", skipped.join("; "));
    }
    let before = n(&p["replayed_before"]);
    if before > 0 && n(&s["replayed"]) == 0 {
        out += &format!("\n  {before} of them were replayed before: they go again (--skip-replayed leaves them out)");
    }
    out
}

/// `ductus search`: messages, hot and archived, newest first. By key or control id one page; a
/// scan (by text, type, or interface, status and dates alone) page after page as the engine reads
/// (about a second each), printed as they come, until `--limit` are found or its dates are read.
pub async fn search(remote: Remote, t: &SearchTerms, json: bool) -> Result<()> {
    let (from, to) = (t.from.as_deref().map(search_time), t.to.as_deref().map(search_time));
    let limit = t.limit.unwrap_or(50).clamp(1, 500) as usize;
    let scans = t.text.is_some() || (t.key.is_none() && t.control_id.is_none());
    let mut found = 0;
    let mut page: Option<String> = None;
    loop {
        let rest = (limit - found).to_string();
        let mut query: Vec<(&str, &str)> = vec![("limit", &rest)];
        query.extend(t.key.as_deref().map(|k| ("key", k)));
        query.extend(t.control_id.as_deref().map(|c| ("control_id", c)));
        query.extend(t.text.as_deref().map(|x| ("text", x)));
        query.extend(t.message_type.as_deref().map(|x| ("type", x)));
        query.extend(t.interface.as_deref().map(|i| ("interface", i)));
        query.extend(t.status.as_deref().map(|s| ("status", s)));
        query.extend(from.as_deref().map(|f| ("from", f)));
        query.extend(to.as_deref().map(|t| ("to", t)));
        query.extend(page.as_deref().map(|p| ("page", p)));
        let answer = remote.get_with("/search", &query).await?;
        if json {
            println!("{}", serde_json::to_string_pretty(&answer)?);
            return Ok(());
        }
        let messages = answer["messages"].as_array().cloned().unwrap_or_default();
        found += messages.len();
        for m in &messages {
            print_found(m);
        }
        if let Some(n) = answer["unindexed"].as_i64().filter(|n| *n > 0) {
            eprintln!(
                "{n} partition(s) made before 1.3.4 searched without the index, slower: database maintenance builds it (DOC023)"
            );
        }
        page = answer["next"].as_str().map(String::from);
        match (&page, found >= limit, scans) {
            (None, _, _) => break,
            (Some(_), true, _) | (Some(_), _, false) => {
                println!("… more: narrow it with --from/--to, or raise --limit (at most 500)");
                break;
            }
            (Some(_), false, true) => {
                if let Some(at) = answer["scanned_to"].as_str() {
                    eprintln!("… searched back to {}", at.get(..19).unwrap_or(at).replace('T', " "));
                }
            }
        }
    }
    if found == 0 {
        println!("nothing found");
    }
    Ok(())
}

fn print_found(m: &Value) {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let at = m["received_at"].as_str().and_then(|a| a.get(..19)).unwrap_or("?").replace('T', " ");
    let place = match (m["hot"].as_bool() == Some(true), m["archived"].as_bool() == Some(true)) {
        (true, true) => "hot, archived",
        (true, false) => "hot",
        _ => "archived",
    };
    let kept = if m["payload_kept"].as_bool() == Some(true) { "" } else { "; payload no longer kept" };
    println!(
        "{at}  {:<20} {:>8}  {:<12} {:<10} {:<12} {}  ({place}{kept})",
        text(&m["interface"]),
        m["id"].as_i64().unwrap_or(0),
        text(&m["ordering_key"]),
        text(&m["control_id"]),
        text(&m["message_type"]),
        text(&m["status"]),
    );
}

/// `ductus hotspots [interface]`: where each destination's backlog sits, lane by lane.
pub async fn hotspots(remote: Remote, interface: Option<&str>, lanes: Option<usize>) -> Result<()> {
    let lanes = lanes.map(|n| n.to_string());
    let mut query = Vec::new();
    query.extend(interface.map(|i| ("interface", i)));
    query.extend(lanes.as_deref().map(|n| ("lanes", n)));
    let report = remote.every("/hotspots", &query, "destinations").await?;
    let destinations = report["destinations"].as_array().cloned().unwrap_or_default();
    if destinations.is_empty() {
        println!("nothing waiting{}", interface.map(|i| format!(" for `{i}`")).unwrap_or_default());
        return Ok(());
    }
    let int = |v: &Value| v.as_i64().unwrap_or(0);
    for (n, d) in destinations.iter().enumerate() {
        if n > 0 {
            println!();
        }
        let destination = d["destination"].as_str().unwrap_or("?");
        let name = format!("{} → {destination}", d["interface"].as_str().unwrap_or("?"));
        println!("{name}: {}", d["summary"].as_str().unwrap_or("?"));
        let workers = d["workers"].as_array().cloned().unwrap_or_default();
        let lanes = d["lanes"].as_array().cloned().unwrap_or_default();
        // A lane as configured ("lane 8", "old lane 40"), by its stored number.
        let lane_name = |n: i64| {
            lanes
                .iter()
                .find(|l| l["lane"].as_i64() == Some(n))
                .and_then(|l| l["name"].as_str())
                .map_or_else(|| format!("lane {n}"), str::to_string)
        };
        if int(&d["workers_total"]) > 1 {
            println!("  {:<8} {:>6} {:>10}", "worker", "lanes", "waiting");
            for w in &workers {
                let blocked =
                    w["blocked_by"].as_i64().map(|l| format!("  blocked ({})", lane_name(l))).unwrap_or_default();
                println!(
                    "  {:<8} {:>6} {:>10}{blocked}",
                    int(&w["worker"]),
                    int(&w["lanes_waiting"]),
                    int(&w["waiting"])
                );
            }
        }
        println!(
            "  {:<8} {:<7} {:>9}  {:<12} {:<16} {:>10} {:>8}  last error",
            "lane", "worker", "waiting", "first msg", "key", "age", "attempts"
        );
        for l in &lanes {
            let head = &l["head"];
            let worker = l["worker"].as_i64().map(|w| w.to_string()).unwrap_or_else(|| "none".into());
            let waited = ductus_core::monitor::human(Duration::from_secs(int(&head["waiting_seconds"]).max(0) as u64));
            // A held lane says what it waits for instead (its first message isn't being tried).
            let error = match l["held"].as_str() {
                Some(held) => held,
                None => head["last_error"].as_str().and_then(|e| e.lines().next()).unwrap_or(""),
            };
            let lane = lane_name(int(&l["lane"])).replace("old lane ", "old ").replace("lane ", "");
            println!(
                "  {:<8} {:<7} {:>9}  {:<12} {:<16} {:>10} {:>8}  {error}",
                lane,
                worker,
                int(&l["waiting"]),
                int(&head["id"]),
                head["ordering_key"].as_str().unwrap_or("-"),
                waited,
                int(&head["attempts"]),
            );
        }
        let listed = d["lanes"].as_array().map_or(0, Vec::len) as i64;
        if int(&d["lanes_waiting"]) > listed {
            println!("  ({} more lanes waiting: --lanes N lists more)", int(&d["lanes_waiting"]) - listed);
        }
    }
    Ok(())
}

/// `ductus alerts`: open alerts, worst first, and what is silenced.
pub async fn alerts(remote: Remote) -> Result<()> {
    // Only what's printed: the open ones, then the silenced fine ones (not every watched one).
    let report = remote.every("/alerts", &[("open", "true")], "alerts").await?;
    if report["configured"].as_bool() != Some(true) {
        println!("alerts aren't set up: add `alerts:` to ductus.yaml (channels and rules)");
        return Ok(());
    }
    let open = report["alerts"].as_array().cloned().unwrap_or_default();
    let silenced = remote.every("/alerts", &[("silenced", "true")], "alerts").await?;
    let name = |a: &Value| match a["destination"].as_str() {
        Some(d) => format!("{} → {d}", a["interface"].as_str().unwrap_or("?")),
        None => a["interface"].as_str().unwrap_or("?").to_string(),
    };
    if open.is_empty() {
        println!("no open alerts ({} interfaces and destinations watched)", report["total"]);
    }
    for a in &open {
        let since = a["since"].as_str().map(|_| format!(" since {}", local_time(&a["since"]))).unwrap_or_default();
        let mut notes = Vec::new();
        if let Some(by) = a["acknowledged_by"].as_str() {
            notes.push(format!("acknowledged by {by}"));
        }
        if a["recovering_since"].is_string() {
            notes.push("recovering".into());
        }
        if a["muted"].as_bool() == Some(true) {
            notes.push("muted".into());
        }
        let notes = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join(", ")) };
        println!(
            "{:<9} {}: {}{since}{notes}  [alert {}]",
            a["severity"].as_str().unwrap_or("?").to_uppercase(),
            name(a),
            a["state"].as_str().unwrap_or("?"),
            a["id"]
        );
        if let Some(summary) = a["summary"].as_str() {
            println!("          {summary}");
        }
    }
    // Every silence: the open alerts' (listed above too) and the fine ones' (planned work).
    let silenced_open = open.iter().filter(|a| a["silenced_until"].is_string());
    let silenced_fine = silenced["alerts"].as_array().into_iter().flatten();
    for a in silenced_open.chain(silenced_fine) {
        let reason = a["silence_reason"].as_str().map(|r| format!(": {r}")).unwrap_or_default();
        println!(
            "silenced: {} until {} by {}{reason}",
            name(a),
            local_time(&a["silenced_until"]),
            a["silenced_by"].as_str().unwrap_or("?")
        );
    }
    Ok(())
}

/// Bytes as people read them: `512 KB`, `3.2 GB`.
pub(crate) fn size(bytes: i64) -> String {
    let mut value = bytes as f64;
    for unit in ["bytes", "KB", "MB", "GB"] {
        if value < 1024.0 {
            return if unit == "bytes" { format!("{bytes} bytes") } else { format!("{value:.1} {unit}") };
        }
        value /= 1024.0;
    }
    format!("{value:.1} TB")
}

/// `ductus retention confirm <interface>`: apply a shorter retention or shorter archive windows,
/// which delete messages.
pub async fn confirm_retention(remote: Remote, interface: &str) -> Result<()> {
    let path = format!("/retention/{}/confirm", urlencoding(interface));
    let state = remote.call(reqwest::Method::POST, &path, None).await?;
    println!("confirmed: {}", retention_line(&state));
    Ok(())
}

/// Interface names are lower-case letters, digits, `-` and `_` in practice; anything else is
/// percent-encoded so it stays one path segment.
fn urlencoding(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    /// An interface whose isolate keeps more and more gets its advice under its line.
    #[test]
    fn status_says_what_memory_rises() {
        let interfaces = serde_json::json!([
            { "name": "adt", "health": { "summary": "ok" }, "memory": "the heap kept after each full collection rose",
              "destinations": [{ "name": "lab", "health": { "summary": "ok: 0 waiting" } }] },
            { "name": "orders", "health": { "summary": "ok" }, "memory": null, "destinations": [] },
        ]);
        assert_eq!(
            super::health_text(&interfaces),
            "adt                  ok\n  ! memory           the heap kept after each full collection rose\n  → lab              ok: 0 waiting\norders               ok\n"
        );
    }

    /// A replay's dry run, as `ductus archive replay` prints it: where to, how many and from
    /// when, by month when there are several, and what's left out and why.
    #[test]
    fn a_replays_preview_says_where_how_many_and_what_is_left_out() {
        let p = serde_json::json!({
            "to_interface": "lab-backfill", "destinations": ["lab"], "found": 130, "messages": 100,
            "months": { "2026-02": 40, "2026-03": 60 }, "first": null, "last": null, "replayed_before": 5,
            "skipped": { "hot": 20, "no_payload": 10, "replayed": 0, "key_unreadable": 0 },
        });
        assert_eq!(
            super::replay_preview(&p),
            "100 archived messages to replay into `lab-backfill` (destination `lab`), 130 found\n  \
             by month: 2026-02: 40, 2026-03: 60\n  \
             left out: 20 still in the hot store (resend those: `ductus resend`); 10 past their payload window (only \
             their index is kept)\n  \
             5 of them were replayed before: they go again (--skip-replayed leaves them out)"
        );
    }

    /// A period resend's counts name only what it has, by what each delivery was.
    #[test]
    fn a_period_resend_says_what_each_delivery_was() {
        let counts = serde_json::json!({ "quarantined": 5, "filtered": 0, "sent": 1, "none": 2 });
        assert_eq!(super::resend_counts(&counts), "5 quarantined, 1 sent, 2 with no delivery");
    }

    /// A destination with keys paused says how many under its line, never which.
    #[test]
    fn status_says_how_many_keys_are_paused() {
        let interfaces = serde_json::json!([
            { "name": "adt", "health": { "summary": "ok" },
              "destinations": [{ "name": "lab", "health": { "summary": "ok: 0 waiting" }, "paused_keys": 2 },
                               { "name": "archive", "health": { "summary": "ok: 0 waiting" }, "paused_keys": 0 }] },
        ]);
        assert_eq!(
            super::health_text(&interfaces),
            "adt                  ok\n  → lab              ok: 0 waiting\n    ‖ keys           2 keys paused: their messages wait; the other keys go on\n  → archive          ok: 0 waiting\n"
        );
    }

    #[test]
    fn status_says_an_interfaces_links_are_paused() {
        let interfaces = serde_json::json!([
            { "name": "adt-in", "health": { "summary": "ok" }, "destinations": [],
              "link_paused": { "at": "2026-12-02T22:30:00Z", "by": "ops", "reason": null, "until": null } },
        ]);
        assert_eq!(
            super::health_text(&interfaces),
            "adt-in               ok\n  ‖ links            paused by ops (until resumed) (no reason yet); sending engines hold their messages\n"
        );
    }
}
