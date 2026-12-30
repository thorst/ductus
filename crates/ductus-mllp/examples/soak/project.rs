//! `soak project`: the project the engine under test runs, an interface for each feed.

use crate::plan::{FAILS_EVERY, Kind, Plan};
use anyhow::{Context, Result};
use std::path::Path;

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

const RESOURCES: &str = "\
# Where the interfaces reach out to: environments/soak.yaml says where each is.
databases:
  clinic:
    postgres:
      host: ${CLINIC_HOST}
      port: ${CLINIC_PORT}
      database: ${CLINIC_DATABASE}
      user: ${CLINIC_USER}
      password: ${CLINIC_PASSWORD}
apis:
  receiver:
    url: ${RECEIVER_URL}
";

/// The table the `database` feeds write to: a row per patient, so it stays small however long the run.
pub const TABLE: &str = "CREATE TABLE IF NOT EXISTS soak_patients (mrn text PRIMARY KEY, messages bigint NOT NULL)";

/// Where the engine finds the receiver and the database its code uses.
pub struct Places<'a> {
    pub receiver: &'a str,
    /// `postgres://user:password@host:port/database`
    pub clinic: &'a str,
    /// The folder the `file` feeds' two interfaces hand files over in.
    pub exchange: &'a str,
    /// Archive the feeds `Kind::archives` names.
    pub archive: bool,
}

pub fn write(dir: &Path, plan: &Plan, places: &Places) -> Result<()> {
    put(
        dir,
        "ductus.yaml",
        "# The shortest retention: a run longer than 8 days sees partitions dropped.\nretention: 1w\n",
    )?;
    put(dir, "tsconfig.json", TSCONFIG)?;
    put(dir, "resources.yaml", RESOURCES)?;
    put(dir, "clinic.sql", &format!("{TABLE};\n"))?;
    put(dir, "environments/soak.yaml", &environment(plan, places)?)?;
    for feed in 0..plan.feeds {
        for (name, mut yaml, code) in interfaces(feed, plan) {
            if places.archive && Kind::of(feed).archives() {
                yaml.push_str("archive: true\n");
            }
            put(dir, &format!("interfaces/{name}/interface.yaml"), &yaml)?;
            put(dir, &format!("interfaces/{name}/transform.ts"), &code)?;
        }
    }
    Ok(())
}

fn put(dir: &Path, name: &str, text: &str) -> Result<()> {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap_or(dir))?;
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
}

fn environment(plan: &Plan, places: &Places) -> Result<String> {
    let wrong = || format!("the database must read postgres://user:password@host:port/database, not {}", places.clinic);
    let rest = places.clinic.strip_prefix("postgres://").with_context(wrong)?;
    let (login, place) = rest.rsplit_once('@').with_context(wrong)?;
    let (user, password) = login.split_once(':').with_context(wrong)?;
    let (server, database) = place.split_once('/').with_context(wrong)?;
    let (host, port) = server.split_once(':').unwrap_or((server, "5432"));
    let port: u16 = port.parse().with_context(wrong)?;
    let (receiver, http) = (places.receiver, plan.receive_port + 2);
    Ok(format!(
        "variables:\n  RECEIVER: \"{receiver}\"\n  RECEIVER_URL: \"http://{receiver}:{http}\"\n  CLINIC_HOST: \"{host}\"\n  \
         CLINIC_PORT: {port}\n  CLINIC_DATABASE: \"{database}\"\n  CLINIC_USER: \"{user}\"\n  CLINIC_PASSWORD: \"{password}\"\n  \
         EXCHANGE: \"{}\"\n",
        places.exchange
    ))
}

/// The feed's interface name.
fn name(feed: u16) -> String {
    match Kind::of(feed) {
        Kind::Main => "adt-main".into(),
        kind => format!("{}-{feed:04}", kind.name()),
    }
}

/// A feed's interface (two for a file feed and a route): name, interface.yaml, code.
fn interfaces(feed: u16, plan: &Plan) -> Vec<(String, String, String)> {
    let name = name(feed);
    let port = plan.engine_port + feed;
    let hl7 = |source: &str, destination: &str| {
        format!(
            "source: {source}\nscript: transform.ts\nordering: {{ key: PID-3.1 }}\n\
             dedupe: {{ keys: [MSH-10], window: 24h }}\ndestinations: {{ receiver: {destination} }}\n"
        )
    };
    let listen = format!("{{ mllp: {{ port: {port} }} }}");
    let to = |offset: u16| format!("{{ mllp: {{ host: \"${{RECEIVER}}\", port: {} }} }}", plan.receive_port + offset);
    let one = |yaml: String, code: String| vec![(name.clone(), format!("name: {name}\n{yaml}"), code)];
    match Kind::of(feed) {
        Kind::Main => one(format!("{}isolation: dedicated\nworkers: 4\n", hl7(&listen, &to(0))), tag(feed, "")),
        Kind::Plain => one(hl7(&listen, &to(0)), tag(feed, "")),
        Kind::Down => one(hl7(&listen, &to(1)), tag(feed, "")),
        Kind::Failing => {
            let last = FAILS_EVERY - 1;
            let throws = format!(
                "  if (Number(msg.get(\"ZSK-2\")) % {FAILS_EVERY} === {last}) throw new Error(\"this one fails on purpose\");\n"
            );
            one(hl7(&listen, &to(0)), tag(feed, &throws))
        }
        Kind::Http => one(
            format!(
                "source: {{ http: {{ port: {port}, path: /soak }} }}\nscript: transform.ts\nformat: json\n\
                 ordering: {{ key: patient.mrn }}\ndedupe: {{ keys: [id], window: 24h }}\n\
                 destinations: {{ receiver: {{ http: {{ api: receiver, path: /soak }} }} }}\n"
            ),
            format!(
                "type Doc = {{ id: string; patient: {{ mrn: string }} }};\n\
                 export function transform(doc: Doc) {{\n  return {{ ...doc, through: \"{name}\" }};\n}}\n"
            ),
        ),
        Kind::Database => one(
            hl7(&listen, &to(0)),
            "import { db, type Message } from \"@ductus/sdk\";\n\
             export async function transform(msg: Message) {\n  \
               const row = await db(\"clinic\").one<{ messages: number }>(\n    \
                 `INSERT INTO soak_patients (mrn, messages) VALUES ($1, 1)\n     \
                  ON CONFLICT (mrn) DO UPDATE SET messages = soak_patients.messages + 1\n     \
                  RETURNING messages::int AS messages`,\n    \
                 [msg.get(\"PID-3.1\")],\n  \
               );\n  \
               msg.add(\"ZIF\", [\"database\", String(row?.messages ?? 0)]);\n  \
               return msg;\n}\n"
                .into(),
        ),
        Kind::File => {
            let folder = format!("\"${{EXCHANGE}}/{name}\"");
            let mut both = one(hl7(&listen, &format!("{{ file: {{ dir: {folder} }} }}")), tag(feed, ""));
            let pickup = format!("{{ file: {{ dir: {folder}, poll: 2s, after: delete }} }}");
            let second = format!("{name}-pickup");
            both.push((second.clone(), format!("name: {second}\n{}", hl7(&pickup, &to(0))), tag(feed, "")));
            both
        }
        Kind::Route => {
            let second = format!("{name}-second");
            let mut both = one(hl7(&listen, &format!("{{ interface: {second} }}")), tag(feed, ""));
            both.push((second.clone(), format!("name: {second}\n{}", hl7("internal", &to(0))), tag(feed, "")));
            both
        }
    }
}

/// The ordinary code: a field changed and a segment added, with a count kept in the isolate.
fn tag(feed: u16, first: &str) -> String {
    format!(
        "import type {{ Message }} from \"@ductus/sdk\";\nlet handled = 0;\n\
         export function transform(msg: Message) {{\n{first}  handled++;\n  \
           msg.PID[5][1] = msg.PID[5][1].toUpperCase();\n  \
           msg.add(\"ZIF\", [\"feed-{feed}\", String(handled)]);\n  return msg;\n}}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::tests::plan;

    #[test]
    fn an_interface_for_each_feed_and_three_more() {
        let plan = plan();
        let mut names: Vec<String> =
            (0..plan.feeds).flat_map(|f| interfaces(f, &plan)).map(|(name, _, _)| name).collect();
        assert_eq!(names.len(), usize::from(plan.interfaces()));
        names.sort();
        names.dedup();
        assert_eq!(names.len(), usize::from(plan.interfaces()), "each its own name");
    }

    #[test]
    fn the_database_is_read_from_its_url() {
        let places = |clinic| Places { receiver: "10.0.0.5", clinic, exchange: "/x", archive: false };
        let env = environment(&plan(), &places("postgres://u:p@db:5433/clinic")).unwrap();
        assert!(
            env.contains("CLINIC_PORT: 5433\n") && env.contains("RECEIVER_URL: \"http://10.0.0.5:30002\""),
            "{env}"
        );
        assert!(environment(&plan(), &places("db/clinic")).is_err());
    }
}
