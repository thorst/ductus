//! `soak run`: the senders and the receivers in one program, until the run's time is over and
//! everything has arrived. Stop it however you like, and start it again: it goes on where it was.

use crate::journal::{Journal, Record, What};
use crate::plan::Plan;
use crate::receive::Receiver;
use crate::send;
use anyhow::{Result, bail};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Milliseconds into the run, by the system's clock: a restart goes on from the same start.
#[derive(Clone, Copy)]
pub struct Clock(pub i64);

impl Clock {
    pub fn now(self) -> u32 {
        (chrono::Utc::now().timestamp_millis() - self.0).clamp(0, i64::from(u32::MAX)) as u32
    }

    pub async fn until(self, ms: i64) {
        let left = ms - i64::from(self.now());
        if left > 0 {
            tokio::time::sleep(Duration::from_millis(left as u64)).await;
        }
    }

    pub fn stamp(self) -> String {
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
    }
}

/// `seconds`: how long the run sends, from its start. `drain`: how long to wait for the last ones.
pub async fn run(dir: &Path, plan: Plan, engine: String, seconds: f64, drain: Duration) -> Result<()> {
    let clock = Clock(plan.started_ms);
    let (journal, next) = Journal::open(dir, &plan)?;
    journal.write(Record::note(What::Started, clock.now())).await;
    let plan = Arc::new(plan);
    let lanes = plan.lanes();
    let receiver = Receiver { plan: plan.clone(), lanes: Arc::new(lanes.clone()), journal: journal.clone(), clock };
    receiver.start().await?;
    println!(
        "{} {} feeds on {} connections to {engine}:{}+, receiving on {}-{}, for {:.1} h from the start",
        clock.stamp(),
        plan.feeds,
        lanes.len(),
        plan.engine_port,
        plan.receive_port,
        plan.receive_port + 2,
        seconds / 3600.0
    );

    let end = (seconds * 1000.0) as i64;
    let mut sending = tokio::task::JoinSet::new();
    for (lane, seq) in lanes.into_iter().zip(next) {
        sending.spawn(send::lane(plan.clone(), lane, seq, engine.clone(), journal.clone(), clock, end));
    }
    let mut minute = tokio::time::interval(Duration::from_secs(60));
    loop {
        tokio::select! {
            ended = sending.join_next() => match ended {
                None => break,
                Some(Err(e)) => bail!("a sender stopped: {e}"),
                Some(Ok(())) => {}
            },
            _ = minute.tick() => {
                let due = plan.total(f64::from(clock.now()).min(end as f64) / 1000.0) as u64;
                println!("{} due {due} | {}", clock.stamp(), journal.status().await.0);
            }
        }
    }
    println!("{} everything is sent; waiting for the last ones to arrive", clock.stamp());
    let waited = std::time::Instant::now();
    loop {
        let (line, all) = journal.status().await;
        if all || waited.elapsed() > drain {
            // A repeat of one of the last ones would come now.
            tokio::time::sleep(Duration::from_secs(3)).await;
            journal.write(Record::note(What::Ended, clock.now())).await;
            println!("{} {line}", clock.stamp());
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
