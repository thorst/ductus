//! `soak report`: what the journal, the server's samples and the list of events say about a run,
//! as Markdown, ending in PASS or FAIL. Can be made while the run goes on.

use crate::journal::{self, What};
use crate::plan::Plan;
use crate::tally::{Case, Cases, Tally};
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

/// A repeat this long after an event (a kill, an upgrade) is explained by it.
const EXPLAINED_S: i64 = 600;
/// A stretch between restarts is judged for memory only when it's this long: shorter, and the
/// slope is the warm-up's.
const JUDGED_S: i64 = 24 * 3600;
/// Memory may grow this much per million messages, in MB: 100 MB over the ten days' 104 million.
const GROWTH_LIMIT: f64 = 1.0;

pub struct Inputs<'a> {
    pub dir: &'a Path,
    /// The server's samples (`sample.sh`) and events (`event.sh`).
    pub samples: Option<&'a Path>,
    pub events: Option<&'a Path>,
    /// What the server's archive holds (`archived.sh`).
    pub archived: Option<&'a Path>,
    /// How long after a start the engine's memory isn't judged, in seconds.
    pub warm_up: i64,
}

/// Print the report; gives whether the run passed.
pub fn report(inputs: &Inputs) -> Result<bool> {
    let plan = Plan::load(inputs.dir)?;
    let mut run = Run::new(&plan);
    journal::read(inputs.dir, |r| run.add(&r))?;
    let events = inputs.events.map(read_events).transpose()?.unwrap_or_default();
    let samples = inputs.samples.map(Samples::read).transpose()?;
    let running = !run.ended;

    let mut problems: Vec<String> = Vec::new();
    let mut out = String::new();
    run.summary(&mut out, &plan, running);
    run.judge(&mut out, &plan, inputs, &events, running, &mut problems)?;
    if let Some(path) = inputs.archived {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        run.archive(&mut out, &read_archived(&text)?, running, &mut problems);
    }
    run.hours(&mut out, &plan);
    std::fs::write(inputs.dir.join("hours.csv"), run.hours_csv(&plan)).context("writing hours.csv")?;
    if !events.is_empty() {
        out += "\n## Events\n\n";
        for (at, what) in &events {
            let _ = writeln!(out, "- {} {what}", time(*at));
        }
    }
    if let Some(samples) = &samples {
        samples.judge(&mut out, &run, &plan, inputs.warm_up, &mut problems);
    }
    let verdict = if problems.is_empty() { "PASS".to_string() } else { format!("FAIL: {}", problems.join("; ")) };
    println!("{out}\n{verdict}");
    Ok(problems.is_empty())
}

fn time(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

/// Waits counted by the millisecond, so a percentile over 100 million of them is exact and small.
#[derive(Clone)]
struct Times {
    counts: Vec<u32>,
    longest: u32,
    total: u64,
}

/// Waits from here on are counted together (`longest` is still exact).
const LONGEST_COUNTED: usize = 60_000;

impl Times {
    fn new() -> Self {
        Self { counts: Vec::new(), longest: 0, total: 0 }
    }

    fn add(&mut self, ms: u32) {
        let i = (ms as usize).min(LONGEST_COUNTED);
        if self.counts.len() <= i {
            self.counts.resize(i + 1, 0);
        }
        self.counts[i] += 1;
        self.longest = self.longest.max(ms);
        self.total += 1;
    }

    fn merge(&mut self, other: &Times) {
        if self.counts.len() < other.counts.len() {
            self.counts.resize(other.counts.len(), 0);
        }
        self.counts.iter_mut().zip(&other.counts).for_each(|(a, b)| *a += b);
        self.longest = self.longest.max(other.longest);
        self.total += other.total;
    }

    /// The wait that `part` of them stayed within.
    fn within(&self, part: f64) -> u32 {
        let wanted = (self.total as f64 * part).ceil() as u64;
        let mut so_far = 0;
        for (ms, n) in self.counts.iter().enumerate() {
            so_far += u64::from(*n);
            if so_far >= wanted.max(1) {
                return if ms == LONGEST_COUNTED { self.longest } else { ms as u32 };
            }
        }
        self.longest
    }
}

struct Hour {
    ack: Times,
    through: Times,
}

/// The journal, read once.
struct Run {
    tally: Tally,
    hours: Vec<Hour>,
    /// Messages acknowledged in all by the end of each minute of the run.
    minutes: Vec<u64>,
    acked: u64,
    /// Starts of this program, and the receiver's outages: milliseconds into the run.
    starts: Vec<u32>,
    outages: u32,
    last: u32,
    ended: bool,
}

impl Run {
    fn new(plan: &Plan) -> Self {
        let tally = Tally::new(plan);
        Self {
            tally,
            hours: Vec::new(),
            minutes: Vec::new(),
            acked: 0,
            starts: Vec::new(),
            outages: 0,
            last: 0,
            ended: false,
        }
    }

    fn add(&mut self, r: &journal::Record) {
        let before = self.tally.arrived;
        self.tally.add(r);
        self.last = self.last.max(r.at);
        let hour = (r.at / 3_600_000) as usize;
        while self.hours.len() <= hour {
            self.hours.push(Hour { ack: Times::new(), through: Times::new() });
        }
        match r.what {
            What::Acked { .. } => {
                self.hours[hour].ack.add(r.took);
                self.acked += 1;
                let minute = (r.at / 60_000) as usize;
                let so_far = self.minutes.last().copied().unwrap_or(0);
                if self.minutes.len() <= minute {
                    self.minutes.resize(minute + 1, so_far);
                }
                self.minutes[minute] = self.acked;
            }
            // Repeats aren't deliveries: their time says when the crash was.
            What::Arrived { .. } if self.tally.arrived > before => self.hours[hour].through.add(r.took),
            What::Started => {
                self.starts.push(r.at);
                self.ended = false;
            }
            What::Ended => self.ended = true,
            What::Down(true) => self.outages += 1,
            _ => {}
        }
    }

    /// Messages acknowledged by this moment (Unix seconds).
    fn acked_by(&self, plan: &Plan, unix: i64) -> u64 {
        let minute = (unix - plan.started_ms / 1000) / 60;
        if minute < 0 || self.minutes.is_empty() {
            return 0;
        }
        self.minutes[(minute as usize).min(self.minutes.len() - 1)]
    }

    fn summary(&self, out: &mut String, plan: &Plan, running: bool) {
        let t = &self.tally;
        let seconds = f64::from(self.last) / 1000.0;
        let (mut ack, mut through) = (Times::new(), Times::new());
        for h in &self.hours {
            ack.merge(&h.ack);
            through.merge(&h.through);
        }
        let _ = writeln!(
            out,
            "# Soak run{}\n\n- **Run:** {:.1} hours from {}, {} interfaces, {:.0} messages a second on average \
             ({:.0}, and {:.0} for {:.0} s of every {:.0} s)",
            if running { " (not ended yet)" } else { "" },
            seconds / 3600.0,
            time(plan.started_ms / 1000),
            plan.interfaces(),
            self.acked as f64 / seconds.max(1.0),
            plan.rate,
            plan.burst_rate,
            plan.burst_s,
            plan.cycle_s,
        );
        let _ = writeln!(
            out,
            "- **Acknowledged:** {} messages ({} after more than one try); to the ACK: {} ms for half of them, \
             {} ms for 99%, {} ms at most",
            t.acked_total(),
            t.retried,
            ack.within(0.5),
            ack.within(0.99),
            ack.longest
        );
        let _ = writeln!(
            out,
            "- **Arrived:** {} messages; from the first try to the receiver: {} ms for half of them, {} ms for 99%, \
             {} s at most (the receiver that goes down was down {} times)",
            t.arrived,
            through.within(0.5),
            through.within(0.99),
            through.longest / 1000,
            self.outages
        );
        if self.starts.len() > 1 {
            let at: Vec<String> =
                self.starts[1..].iter().map(|ms| time((plan.started_ms + i64::from(*ms)) / 1000)).collect();
            let _ = writeln!(out, "- The senders and the receiver were started again at {}", at.join(", "));
        }
    }

    fn judge(
        &self,
        out: &mut String,
        plan: &Plan,
        inputs: &Inputs,
        events: &[(i64, String)],
        running: bool,
        problems: &mut Vec<String>,
    ) -> Result<()> {
        let t = &self.tally;
        out.push_str("\n## Every message\n\n| | Messages | |\n|---|---|---|\n");
        let missing = t.missing();
        let explained = |case: &Case| {
            let at = (plan.started_ms + i64::from(case.at)) / 1000;
            // A second's grace: the server's clock isn't ours.
            events.iter().any(|(event, _)| (-2..=EXPLAINED_S).contains(&(at - event)))
        };
        let unexplained = t.repeated.kept.iter().filter(|c| !explained(c)).count();
        let row = |out: &mut String, what: &str, count: u64, note: &str| {
            let _ = writeln!(out, "| {what} | {count} | {note} |");
        };
        let on_its_way = if running { "the run hasn't ended: some may be on their way" } else { "" };
        row(out, if running { "Not arrived yet" } else { "Lost" }, missing.len() as u64, on_its_way);
        row(out, "Out of order within a patient", t.out_of_order.count, "");
        row(out, "Damaged (another patient or body)", t.damaged.count, "");
        row(out, "Arrived though the code threw", t.should_have_failed.count, "");
        row(out, "Sent by no feed", t.strangers.count, "");
        let of = format!("{unexplained} not within 10 minutes of an event");
        row(out, "Arrived twice", t.repeated.count, if events.is_empty() { "no events given" } else { &of });
        row(out, "Quarantined on purpose", t.failed_on_purpose(), "the failing feed's, rightly absent");

        if !missing.is_empty() {
            let mut times: HashMap<(u16, u32), u32> = missing.iter().take(1000).map(|m| (*m, 0)).collect();
            journal::read(inputs.dir, |r| {
                if let (What::Acked { .. }, Some(at)) = (r.what, times.get_mut(&(r.lane, r.seq))) {
                    *at = r.at;
                }
            })?;
            let kept = times.into_iter().map(|((lane, seq), at)| Case { lane, seq, at }).collect();
            self.list(out, plan, "Not arrived, by when the engine acknowledged them", &Cases { count: 0, kept });
            if !running {
                problems.push(format!("{} lost", missing.len()));
            }
        }
        for (what, cases) in [
            ("out of order", &t.out_of_order),
            ("damaged", &t.damaged),
            ("arrived though the code threw", &t.should_have_failed),
            ("sent by no feed", &t.strangers),
        ] {
            if cases.count > 0 {
                self.list(out, plan, what, cases);
                problems.push(format!("{} {what}", cases.count));
            }
        }
        if t.repeated.count > 0 {
            self.list(out, plan, "Arrived twice", &t.repeated);
            if !events.is_empty() && unexplained > 0 {
                problems.push(format!("{unexplained} arrived twice without an event to explain it"));
            }
        }
        if t.arrived == 0 {
            problems.push("nothing arrived".into());
        }
        Ok(())
    }

    /// Every message acknowledged on an archived feed is in the archive: a lane's are numbered from
    /// 0, so as many different numbers as the highest plus 1 leaves no gap.
    fn archive(&self, out: &mut String, held: &HashMap<u16, Held>, running: bool, problems: &mut Vec<String>) {
        out.push_str(
            "\n## The archive\n\n| Feed | Acknowledged | Archived | Not archived | Repeats |\n|---|---|---|---|---|\n",
        );
        let mut feeds: Vec<(&str, [u64; 4])> = Vec::new();
        for (lane, acked) in self.tally.acked_by_lane().filter(|(l, _)| l.kind.archives()) {
            let h = held.get(&lane.id).copied().unwrap_or_default();
            // Gaps below the highest archived, and what was acknowledged after it.
            let missing = h.next.saturating_sub(h.different) + u64::from(acked).saturating_sub(h.next);
            let name = lane.kind.name();
            if feeds.last().is_none_or(|(n, _)| *n != name) {
                feeds.push((name, [0; 4]));
            }
            if let Some((_, sums)) = feeds.last_mut() {
                let add = [u64::from(acked), h.different, missing, h.rows - h.different];
                sums.iter_mut().zip(add).for_each(|(sum, n)| *sum += n);
            }
        }
        for (name, [acked, archived, missing, repeats]) in feeds {
            let _ = writeln!(out, "| {name} | {acked} | {archived} | {missing} | {repeats} |");
            if missing > 0 && !running {
                problems.push(format!("{missing} of {name} not archived"));
            }
        }
    }

    /// The first cases of a kind, by time.
    fn list(&self, out: &mut String, plan: &Plan, what: &str, cases: &Cases) {
        let mut kept = cases.kept.clone();
        kept.sort_by_key(|c| (c.at, c.lane, c.seq));
        let _ = writeln!(out, "\n{what}:\n");
        for c in kept.iter().take(20) {
            let lane = &self.tally.lanes[usize::from(c.lane)];
            let at = time((plan.started_ms + i64::from(c.at)) / 1000);
            let _ = writeln!(out, "- {at} `L{}-{}` ({}, feed {})", c.lane, c.seq, lane.kind.name(), lane.feed);
        }
        if kept.len() > 20 {
            let _ = writeln!(out, "- and {} more", kept.len() - 20);
        }
    }

    /// By the hour, or by the day for a run over two days.
    fn hours(&self, out: &mut String, plan: &Plan) {
        let size = if self.hours.len() > 48 { 24 } else { 1 };
        let unit = if size == 1 { "Hour" } else { "Day" };
        let _ = writeln!(
            out,
            "\n## By the {}\n\n| {unit} | Acknowledged | Due | ACK 50% / 99% / longest, ms | Through 50% / 99% / longest, ms |\n\
             |---|---|---|---|---|",
            unit.to_lowercase()
        );
        for (i, hours) in self.hours.chunks(size).enumerate() {
            let (mut ack, mut through) = (Times::new(), Times::new());
            for h in hours {
                ack.merge(&h.ack);
                through.merge(&h.through);
            }
            let from = (i * size) as f64 * 3600.0;
            let to = (from + size as f64 * 3600.0).min(f64::from(self.last) / 1000.0);
            let _ = writeln!(
                out,
                "| {} | {} | {:.0} | {} / {} / {} | {} / {} / {} |",
                i + 1,
                ack.total,
                plan.total(to) - plan.total(from),
                ack.within(0.5),
                ack.within(0.99),
                ack.longest,
                through.within(0.5),
                through.within(0.99),
                through.longest
            );
        }
    }

    /// The same for every hour, for graphs.
    fn hours_csv(&self, plan: &Plan) -> String {
        let mut csv = String::from(
            "start,acked,ack_p50_ms,ack_p99_ms,ack_max_ms,arrived,through_p50_ms,through_p99_ms,through_max_ms\n",
        );
        for (i, h) in self.hours.iter().enumerate() {
            let (a, t) = (&h.ack, &h.through);
            let _ = writeln!(
                csv,
                "{},{},{},{},{},{},{},{},{}",
                plan.started_ms / 1000 + i as i64 * 3600,
                a.total,
                a.within(0.5),
                a.within(0.99),
                a.longest,
                t.total,
                t.within(0.5),
                t.within(0.99),
                t.longest
            );
        }
        csv
    }
}

/// `events.csv`: `unix seconds,what`, a line each.
/// What the archive holds of a lane.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Held {
    rows: u64,
    /// Different messages among them: a sender's resend is a message (a duplicate) of its own.
    different: u64,
    /// The highest number, plus 1.
    next: u64,
}

/// `archived.csv`: lane, rows, different numbers, the highest plus 1.
fn read_archived(text: &str) -> Result<HashMap<u16, Held>> {
    let line = |line: &str| -> Option<(u16, Held)> {
        let mut parts = line.split(',');
        let lane = parts.next()?.parse().ok()?;
        let mut number = || parts.next()?.trim().parse::<u64>().ok();
        let held = Held { rows: number()?, different: number()?, next: number()? };
        (held.different <= held.rows).then_some((lane, held))
    };
    text.lines()
        .skip(1)
        .map(|l| line(l).with_context(|| format!("archived.csv has a line that isn't one: {l:?}")))
        .collect()
}

fn read_events(path: &Path) -> Result<Vec<(i64, String)>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let (at, what) = l.split_once(',').with_context(|| format!("an event reads `seconds,what`, not {l:?}"))?;
            Ok((at.parse().with_context(|| format!("{at:?} isn't a time in seconds"))?, what.to_string()))
        })
        .collect()
}

/// `samples.csv`: a header line, then a line of numbers per sample (empty: couldn't be read then).
struct Samples {
    names: Vec<String>,
    rows: Vec<Vec<Option<f64>>>,
}

impl Samples {
    fn read(path: &Path) -> Result<Self> {
        Self::parse(&std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?)
    }

    fn parse(text: &str) -> Result<Self> {
        let mut lines = text.lines();
        let names: Vec<String> = lines.next().unwrap_or_default().split(',').map(str::to_string).collect();
        let rows: Vec<Vec<Option<f64>>> = lines.map(|l| l.split(',').map(|v| v.parse().ok()).collect()).collect();
        for wanted in ["time", "pid", "rss_kb"] {
            if !names.iter().any(|n| n == wanted) {
                bail!("the samples have no `{wanted}` column");
            }
        }
        if let Some(i) = rows.iter().position(|r| r.len() != names.len()) {
            bail!("sample {} has {} values, the header {}", i + 1, rows[i].len(), names.len());
        }
        Ok(Self { names, rows })
    }

    fn value(&self, row: &[Option<f64>], name: &str) -> Option<f64> {
        row[self.names.iter().position(|n| n == name)?]
    }

    /// Samples in a row of the same engine process.
    fn stretches(&self) -> Vec<&[Vec<Option<f64>>]> {
        self.rows
            .chunk_by(|a, b| self.value(a, "pid") == self.value(b, "pid"))
            .filter(|s| self.value(&s[0], "pid").is_some_and(|pid| pid > 0.0))
            .collect()
    }

    fn judge(&self, out: &mut String, run: &Run, plan: &Plan, warm_up: i64, problems: &mut Vec<String>) {
        out.push_str(
            "\n## The server\n\nEach stretch is one engine process. Growth is in MB per million messages, \
             after the warm-up.\n\n\
             | From | Hours | Memory, MB (first → last, most) | Growth | Kept by code, MB | Growth | Threads | Open files | Connections |\n\
             |---|---|---|---|---|---|---|---|---|\n",
        );
        for stretch in self.stretches() {
            let at = |row: &[Option<f64>]| self.value(row, "time").unwrap_or(0.0) as i64;
            let (from, to) = (at(&stretch[0]), at(&stretch[stretch.len() - 1]));
            let warm: Vec<_> = stretch.iter().filter(|r| at(r) - from >= warm_up).collect();
            // (millions of messages so far, the value)
            let points = |name: &str, scale: f64| -> Vec<(f64, f64)> {
                let point = |r: &&Vec<Option<f64>>| {
                    Some((run.acked_by(plan, at(r)) as f64 / 1e6, self.value(r, name)? / scale))
                };
                warm.iter().filter_map(point).collect()
            };
            let (memory, heaps) = (points("rss_kb", 1024.0), points("heap_old_live", 1048576.0));
            let growth = slope(&memory);
            let column = |name: &str, scale: f64| -> String {
                let v: Vec<f64> = stretch.iter().filter_map(|r| self.value(r, name)).map(|v| v / scale).collect();
                let (Some(first), Some(last)) = (v.first(), v.last()) else { return "?".into() };
                format!("{first:.0} → {last:.0}, {:.0}", v.iter().copied().fold(0.0, f64::max))
            };
            let per_million = |s: Option<f64>| s.map_or("too short".into(), |s| format!("{s:+.2}"));
            let _ = writeln!(
                out,
                "| {} | {:.1} | {} | {} | {} | {} | {} | {} | {} |",
                time(from),
                (to - from) as f64 / 3600.0,
                column("rss_kb", 1024.0),
                per_million(growth),
                column("heap_old_live", 1048576.0),
                per_million(slope(&heaps)),
                column("threads", 1.0),
                column("fds", 1.0),
                column("db_connections", 1.0),
            );
            if let Some(growth) = growth
                && to - from >= JUDGED_S
                && growth > GROWTH_LIMIT
            {
                problems.push(format!("memory grew {growth:.2} MB per million messages from {}", time(from)));
            }
        }
        self.over_time(out, run, plan);
        self.database(out, run, plan);
    }

    /// The curve the growth figures sum up: the last sample of each hour of the run (each day past
    /// two days), and the most memory within it. A run or a stretch too short to be judged is read
    /// from this by eye: a warm-up rises, then levels or falls; a leak keeps climbing.
    fn over_time(&self, out: &mut String, run: &Run, plan: &Plan) {
        let at = |row: &[Option<f64>]| self.value(row, "time").unwrap_or(0.0) as i64;
        let start = plan.started_ms / 1000;
        let Some(last) = self.rows.last() else { return };
        let size = if at(last) - start > 48 * 3600 { 24 * 3600 } else { 3600 };
        let unit = if size == 3600 { "Hour" } else { "Day" };
        let _ = writeln!(
            out,
            "\n| {unit} | At | Messages, millions | Memory, MB (then, most) | Kept by code, MB | Open files | Engine |\n\
             |---|---|---|---|---|---|---|"
        );
        let number = |row: &[Option<f64>], name: &str, scale: f64| {
            self.value(row, name).map_or("?".into(), |v| format!("{:.0}", v / scale))
        };
        let mut engine = None;
        for chunk in self.rows.chunk_by(|a, b| (at(a) - start).div_euclid(size) == (at(b) - start).div_euclid(size)) {
            let row = &chunk[chunk.len() - 1];
            let period = (at(row) - start).div_euclid(size);
            let most = chunk.iter().filter_map(|r| self.value(r, "rss_kb")).fold(0.0, f64::max) / 1024.0;
            // Every engine process that ran in it, the first one marked new only if it is.
            let mut pids: Vec<f64> = chunk.iter().filter_map(|r| self.value(r, "pid")).filter(|p| *p > 0.0).collect();
            pids.dedup();
            let started: Vec<String> = pids
                .iter()
                .filter(|p| {
                    let new = engine != Some(**p);
                    engine = Some(**p);
                    new
                })
                .map(|p| format!("{p:.0}"))
                .collect();
            let _ = writeln!(
                out,
                "| {} | {} | {:.2} | {} / {most:.0} | {} | {} | {} |",
                if period < 0 { "before".to_string() } else { (period + 1).to_string() },
                time(at(row)),
                run.acked_by(plan, at(row)) as f64 / 1e6,
                number(row, "rss_kb", 1024.0),
                number(row, "heap_old_live", 1048576.0),
                number(row, "fds", 1.0),
                if started.is_empty() { String::new() } else { format!("new: {}", started.join(", ")) },
            );
        }
    }

    fn database(&self, out: &mut String, run: &Run, plan: &Plan) {
        let (Some(first), Some(last)) = (self.rows.first(), self.rows.last()) else { return };
        let at = |row: &[Option<f64>]| run.acked_by(plan, self.value(row, "time").unwrap_or(0.0) as i64) as f64;
        let messages = at(last) - at(first);
        out.push_str("\n| Database | First, MB | Last, MB | Bytes per message |\n|---|---|---|---|\n");
        for name in self.names.iter().filter(|n| n.ends_with("_bytes")) {
            let (Some(a), Some(b)) = (self.value(first, name), self.value(last, name)) else { continue };
            let each = if messages >= LEAST_MESSAGES * 1e6 { format!("{:.0}", (b - a) / messages) } else { "?".into() };
            let _ = writeln!(out, "| {name} | {:.0} | {:.0} | {each} |", a / 1048576.0, b / 1048576.0);
        }
    }
}

/// Fewer messages than this (in millions) say nothing about growth.
const LEAST_MESSAGES: f64 = 0.1;

/// The straight line through the points (least squares): how much y grows with each x, which is
/// in millions of messages. `None` with too little to draw one through.
fn slope(points: &[(f64, f64)]) -> Option<f64> {
    if points.len() < 3 || points[points.len() - 1].0 - points[0].0 < LEAST_MESSAGES {
        return None;
    }
    let n = points.len() as f64;
    let (mx, my) = (points.iter().map(|p| p.0).sum::<f64>() / n, points.iter().map(|p| p.1).sum::<f64>() / n);
    let spread: f64 = points.iter().map(|p| (p.0 - mx).powi(2)).sum();
    Some(points.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>() / spread)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::Record;
    use crate::plan::tests::plan;

    #[test]
    fn percentiles_are_exact() {
        let mut t = Times::new();
        (1..=100).for_each(|ms| t.add(ms));
        assert_eq!((t.within(0.5), t.within(0.99), t.longest), (50, 99, 100));
        t.add(3_600_000);
        assert_eq!((t.within(1.0), t.longest), (3_600_000, 3_600_000));
        assert_eq!(Times::new().within(0.5), 0);
    }

    #[test]
    fn growth_is_judged_per_engine_process_and_only_over_a_day() {
        let plan = plan();
        let mut run = Run::new(&plan);
        // Two days at a million messages a day, an ACK standing for many.
        run.minutes = (0..2880).map(|m| m * 1_000_000 / 1440).collect();
        let judge = |growth_kb_per_hour: i64, pid_changes_at: i64| {
            let mut text = String::from("time,pid,rss_kb,db_bytes\n");
            for hour in 0..48 {
                let pid = if hour < pid_changes_at { 10 } else { 11 };
                let _ = writeln!(text, "{},{pid},{},", hour * 3600, 400_000 + hour * growth_kb_per_hour);
            }
            let (mut out, mut problems) = (String::new(), Vec::new());
            Samples::parse(&text).unwrap().judge(&mut out, &run, &plan, 3600, &mut problems);
            problems
        };
        assert!(judge(10, 99).is_empty(), "0.2 MB a million messages");
        assert_eq!(judge(1024, 99).len(), 1, "24 MB a million messages");
        assert!(judge(1024, 24).is_empty(), "two stretches under a day each");
        assert!(Samples::parse("time,pid,rss_kb\n1,2\n").is_err());
    }

    #[test]
    fn memory_over_time_has_a_line_per_hour_then_per_day_and_names_new_engines() {
        let plan = plan();
        let run = Run::new(&plan);
        let table = |hours: i64| {
            // Every 5 minutes, from 10 minutes before the start; a new engine 2 hours in.
            let mut text = String::from("time,pid,rss_kb,fds\n");
            for i in -2..hours * 12 {
                let pid = if i < 24 { 10 } else { 11 };
                let _ = writeln!(text, "{},{pid},{},4000", i * 300, 200_000 + i * 1024);
            }
            let mut out = String::new();
            Samples::parse(&text).unwrap().over_time(&mut out, &run, &plan);
            out
        };
        let short = table(3);
        let lines: Vec<&str> = short.lines().filter(|l| l.starts_with("| ")).skip(1).collect();
        assert_eq!(lines.len(), 4, "before, then three hours:\n{short}");
        assert!(lines[0].starts_with("| before |") && lines[0].ends_with("| new: 10 |"), "{short}");
        assert!(lines[1].ends_with("| 4000 |  |"), "the same engine goes on: {short}");
        assert!(lines[3].starts_with("| 3 |") && lines[3].ends_with("| new: 11 |"), "{short}");
        // The last sample of hour 3 (i = 35: 200,000 + 35 × 1,024 KB is 230 MB), the most in it the same.
        assert!(lines[3].contains("| 230 / 230 |"), "{short}");
        let long = table(72);
        assert_eq!(long.lines().filter(|l| l.starts_with("| ")).count(), 1 + 1 + 3, "days:\n{long}");
    }

    #[test]
    fn a_message_missing_from_the_archive_fails_the_run() {
        let plan = plan();
        let mut run = Run::new(&plan);
        for lane in plan.lanes().iter().filter(|l| l.kind.archives()) {
            for seq in 0..4 {
                run.add(&Record { what: What::Acked { tries: 1 }, lane: lane.id, seq, at: 0, took: 1 });
            }
        }
        let judge = |first: &str| {
            let lanes = plan.lanes();
            let rest = lanes.iter().filter(|l| l.kind.archives()).skip(1).map(|l| format!("{},4,4,4\n", l.id));
            let text = format!("lane,rows,different,next\n{first}{}", rest.collect::<String>());
            let (mut out, mut problems) = (String::new(), Vec::new());
            run.archive(&mut out, &read_archived(&text).unwrap(), false, &mut problems);
            problems
        };
        assert!(judge("0,4,4,4\n").is_empty());
        assert!(judge("0,6,4,4\n").is_empty(), "a resend archived as a duplicate");
        assert_eq!(judge("0,3,3,4\n"), ["1 of adt-main not archived"], "a gap");
        assert_eq!(judge("0,4,2,3\n"), ["2 of adt-main not archived"], "a gap, and the last");
        assert_eq!(judge(""), ["4 of adt-main not archived"], "nothing at all");
        assert!(read_archived("lane,rows\n0,x\n").is_err());
    }

    #[test]
    fn a_repeat_doesnt_count_as_a_delivery() {
        let mut run = Run::new(&plan());
        for at in [5, 600_000] {
            run.add(&Record { what: What::Arrived { whole: true }, lane: 3, seq: 0, at, took: at });
        }
        assert_eq!((run.hours[0].through.total, run.hours[0].through.longest), (1, 5));
    }
}
