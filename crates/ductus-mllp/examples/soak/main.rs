//! The soak test's senders, receiver and judge (`scripts/soak/README.md` says how a run goes). Not
//! part of `ductus`: it shares only the MLLP framing with the engine, reads messages its own way,
//! and keeps its own record of what was acknowledged and what arrived.
//!
//!   soak project --out DIR …    the project for the engine under test
//!   soak run --dir DIR …        send and receive; start it again and it goes on
//!   soak report --dir DIR …     what happened, ending in PASS or FAIL

mod journal;
mod message;
mod plan;
mod project;
mod receive;
mod report;
mod run;
mod send;
mod tally;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use plan::Plan;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Parser)]
#[command(about = "The soak test's senders, receiver and judge")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Write the project the engine under test runs: an interface for each feed, and three more.
    Project {
        #[arg(long)]
        out: PathBuf,
        /// This machine's address, as the engine reaches it.
        #[arg(long)]
        receiver: String,
        /// The database the interfaces' code uses: postgres://user:password@host:port/database.
        #[arg(long)]
        clinic: String,
        /// The folder two interfaces hand files over in (the engine must be able to write there).
        #[arg(long)]
        exchange: String,
        /// Archive the biggest feed and the one whose receiver goes down (`archive: true`).
        #[arg(long)]
        archive: bool,
        #[command(flatten)]
        load: Load,
    },
    /// Send and receive. A folder with a run in it goes on with that run (its own load, not the
    /// options'), so a restart needs the same command and nothing else.
    Run {
        /// The run's folder: its plan and its journal.
        #[arg(long)]
        dir: PathBuf,
        /// The engine's address.
        #[arg(long)]
        engine: String,
        /// How long to send, counted from the run's first start.
        #[arg(long, value_parser = duration)]
        r#for: Duration,
        /// How long to wait for the last messages to arrive once everything is sent.
        #[arg(long, default_value = "30m", value_parser = duration)]
        drain: Duration,
        #[command(flatten)]
        load: Load,
    },
    /// What happened, in Markdown, ending in PASS or FAIL (exit code 1). Also writes hours.csv.
    Report {
        #[arg(long)]
        dir: PathBuf,
        /// The server's samples.csv.
        #[arg(long)]
        samples: Option<PathBuf>,
        /// The server's events.csv: arrivals twice are explained by these.
        #[arg(long)]
        events: Option<PathBuf>,
        /// The server's archived.csv (`archived.sh`, once the archive has caught up): every message
        /// acknowledged must be in it.
        #[arg(long)]
        archived: Option<PathBuf>,
        /// How long after an engine's start its memory isn't judged.
        #[arg(long, default_value = "1h", value_parser = duration)]
        warm_up: Duration,
    },
}

/// The load: by default 120 messages a second on average, ten times a mid-size hospital's.
#[derive(Args)]
struct Load {
    /// Feeds; the project has three interfaces more.
    #[arg(long, default_value_t = 998)]
    feeds: u16,
    /// Messages a second outside the bursts.
    #[arg(long, default_value_t = 76.4)]
    rate: f64,
    /// Messages a second in a burst.
    #[arg(long, default_value_t = 600.0)]
    burst_rate: f64,
    /// A burst ends every one of these.
    #[arg(long, default_value = "1h", value_parser = duration)]
    cycle: Duration,
    /// How long a burst is.
    #[arg(long, default_value = "5m", value_parser = duration)]
    burst: Duration,
    /// One receiver goes down once in every one of these.
    #[arg(long, default_value = "24h", value_parser = duration)]
    down_every: Duration,
    /// How far into it.
    #[arg(long, default_value = "10h", value_parser = duration)]
    down_at: Duration,
    /// For how long.
    #[arg(long, default_value = "1h", value_parser = duration)]
    down_for: Duration,
    /// Feed N sends to this port + N.
    #[arg(long, default_value_t = 20000)]
    engine_port: u16,
    /// The receiver listens on this port and the next two.
    #[arg(long, default_value_t = 30000)]
    receive_port: u16,
}

impl Load {
    fn plan(&self, started_ms: i64) -> Result<Plan> {
        let plan = Plan {
            started_ms,
            feeds: self.feeds,
            rate: self.rate,
            burst_rate: self.burst_rate,
            cycle_s: self.cycle.as_secs_f64(),
            burst_s: self.burst.as_secs_f64(),
            down_every_s: self.down_every.as_secs_f64(),
            down_at_s: self.down_at.as_secs_f64(),
            down_for_s: self.down_for.as_secs_f64(),
            engine_port: self.engine_port,
            receive_port: self.receive_port,
        };
        plan.check()?;
        Ok(plan)
    }
}

/// `90s`, `5m`, `24h`, `10d`.
fn duration(text: &str) -> Result<Duration, String> {
    let unit = text.chars().last().unwrap_or_default();
    let seconds = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        'd' => 86400,
        _ => return Err("a duration ends in s, m, h or d: 90s, 5m, 24h, 10d".into()),
    };
    let number = &text[..text.len() - unit.len_utf8()];
    let number: u64 = number.parse().map_err(|_| format!("{number:?} isn't a whole number"))?;
    Ok(Duration::from_secs(number * seconds))
}

#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Project { out, receiver, clinic, exchange, archive, load } => {
            let plan = load.plan(0)?;
            let places = project::Places { receiver: &receiver, clinic: &clinic, exchange: &exchange, archive };
            project::write(&out, &plan, &places)?;
            println!("{} interfaces in {}", plan.interfaces(), out.display());
        }
        Command::Run { dir, engine, r#for, drain, load } => {
            std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
            let plan = if dir.join("plan.json").exists() {
                Plan::load(&dir)?
            } else {
                let plan = load.plan(chrono::Utc::now().timestamp_millis())?;
                plan.save(&dir)?;
                plan
            };
            run::run(&dir, plan, engine, r#for.as_secs_f64(), drain).await?;
        }
        Command::Report { dir, samples, events, archived, warm_up } => {
            let inputs = report::Inputs {
                dir: &dir,
                samples: samples.as_deref(),
                events: events.as_deref(),
                archived: archived.as_deref(),
                warm_up: warm_up.as_secs() as i64,
            };
            if !report::report(&inputs)? {
                std::process::exit(1);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration("90s"), Ok(Duration::from_secs(90)));
        assert_eq!(duration("10d"), Ok(Duration::from_secs(864_000)));
        assert!(duration("5").is_err() && duration("").is_err() && duration("xh").is_err());
    }
}
