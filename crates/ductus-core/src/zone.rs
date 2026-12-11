//! The time zone that wall-clock settings are read in: a schedule's `cron`, `monitor` hours and
//! deadlines, the hour-of-week baselines, and alerts' quiet hours.
//!
//! [`Zone::Server`] (the default) is the server's own zone, as the operating system says (on
//! Windows, the service account's). A named zone (`timezone: America/Chicago`, an IANA name)
//! comes from the zone database built into the binary (jiff's copy of the IANA database), so
//! Windows, Linux and a container with no zone files all read it the same way; it changes with a
//! Ductus release, not with the server's updates.
//!
//! `Zone` is a chrono [`TimeZone`], so croner finds a cron's times in it directly, daylight
//! saving rules included: a time skipped in spring runs at the first minute after the gap, a
//! fixed time that repeats in autumn runs once. The rules themselves come from jiff (chrono-tz
//! is no longer maintained); only the offsets cross over, as chrono's `FixedOffset`.

use anyhow::{Result, anyhow};
use chrono::{DateTime, Datelike, FixedOffset, LocalResult, NaiveDate, NaiveDateTime, Offset, TimeZone, Timelike, Utc};
use jiff::tz::{AmbiguousOffset, TimeZoneDatabase};
use serde::Deserialize;
use std::fmt;
use std::sync::{Mutex, OnceLock};

/// Where wall-clock times are read: the server's zone, or a named one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Zone {
    /// The server's own zone (the default: nothing changes for a site that sets none).
    #[default]
    Server,
    /// An IANA zone from the database inside the binary.
    Named(&'static Named),
}

/// A named zone's rules, loaded once per name and kept for the life of the process (a site
/// names a handful; the database has about 600), so a [`Zone`] stays a small `Copy` value.
#[derive(Debug)]
pub struct Named {
    name: &'static str,
    rules: jiff::tz::TimeZone,
}

impl PartialEq for Named {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for Named {}

/// The database built into the binary, never the server's zone files: the same rules on every
/// machine, changed by a Ductus release.
fn database() -> &'static TimeZoneDatabase {
    static DATABASE: OnceLock<TimeZoneDatabase> = OnceLock::new();
    DATABASE.get_or_init(TimeZoneDatabase::bundled)
}

/// The one [`Named`] for `name`, loading it the first time.
fn named(name: &str, rules: jiff::tz::TimeZone) -> &'static Named {
    static LOADED: OnceLock<Mutex<Vec<&'static Named>>> = OnceLock::new();
    let mut loaded = LOADED.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(found) = loaded.iter().find(|n| n.name == name) {
        return found;
    }
    let new: &'static Named = Box::leak(Box::new(Named { name: Box::leak(name.into()), rules }));
    loaded.push(new);
    new
}

/// Names in the database that are no place's clock: `Factory` reads as "-00", "the local time is
/// unknown" (for machines before they're set up), and chrono-tz never offered it. jiff's own
/// stand-in `Etc/Unknown` has no IANA name, so it is refused without being listed here.
const NOT_A_PLACE: &[&str] = &["Factory"];

impl Zone {
    /// An IANA name as it's spelled in the database (`America/Chicago`, `Europe/Amsterdam`,
    /// `UTC`). A name in the wrong case is refused with the right spelling.
    pub fn parse(name: &str) -> Result<Self> {
        let name = name.trim();
        // jiff finds a name in any case; the setting must spell it as the database does, so one
        // site's files read the same as another's.
        let found = database().get(name).ok().and_then(|tz| Some((tz.iana_name()?.to_owned(), tz)));
        let hint = match found.filter(|(spelled, _)| !NOT_A_PLACE.contains(&spelled.as_str())) {
            Some((spelled, tz)) if spelled == name => return Ok(Self::Named(named(name, tz))),
            Some((spelled, _)) => format!("did you mean `{spelled}`?"),
            None => "give an IANA name such as `America/Chicago`, `Europe/Amsterdam` or `UTC` \
                     (the list: https://en.wikipedia.org/wiki/List_of_tz_database_time_zones)"
                .into(),
        };
        Err(anyhow!("unknown time zone `{name}`: {hint}"))
    }

    /// Every name `parse` takes (the configuration's JSON Schema lists them for editors).
    pub fn names() -> impl Iterator<Item = &'static str> {
        static NAMES: OnceLock<Vec<String>> = OnceLock::new();
        NAMES
            .get_or_init(|| {
                let mut names: Vec<String> = database()
                    .available()
                    .map(|n| n.as_str().to_owned())
                    .filter(|n| !NOT_A_PLACE.contains(&n.as_str()))
                    .collect();
                names.sort();
                names
            })
            .iter()
            .map(String::as_str)
    }

    /// `t` on this zone's clock.
    pub fn at(self, t: DateTime<Utc>) -> DateTime<Zone> {
        t.with_timezone(&self)
    }

    /// The moment this zone's clock shows `time`. A time the clock skips (spring forward) is the
    /// first minute after the gap; a time it shows twice (fall back) is the first of the two.
    pub fn moment(self, time: NaiveDateTime) -> DateTime<Utc> {
        match self.from_local_datetime(&time) {
            LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => return t.with_timezone(&Utc),
            LocalResult::None => {}
        }
        // In a gap: walk to its end, a minute at a time (gaps are an hour, rarely a day).
        let mut next = time.with_second(0).unwrap_or(time);
        for _ in 0..2 * 24 * 60 {
            next += chrono::Duration::minutes(1);
            if let Some(t) = self.from_local_datetime(&next).earliest() {
                return t.with_timezone(&Utc);
            }
        }
        time.and_utc()
    }

    /// Words for messages: `America/Chicago`, or `the server's time zone`.
    pub fn describe(self) -> String {
        match self {
            Zone::Server => "the server's time zone".into(),
            Zone::Named(named) => named.name.into(),
        }
    }

    fn offset(self, fixed: FixedOffset) -> ZoneOffset {
        ZoneOffset { zone: self, fixed }
    }
}

/// jiff's offset as chrono's. Every offset in the database is well inside a day, which is all
/// chrono refuses.
fn fixed(offset: jiff::tz::Offset) -> FixedOffset {
    FixedOffset::east_opt(offset.seconds()).unwrap_or(FixedOffset::east_opt(0).expect("zero is an offset"))
}

/// A chrono wall-clock time as jiff's. jiff's calendar ends at the years ±9999; a time past them
/// takes the rules of the last year (no schedule reaches there).
fn civil(time: &NaiveDateTime) -> jiff::civil::DateTime {
    let year = time.year().clamp(-9999, 9999) as i16;
    let nanosecond = time.nanosecond().min(999_999_999) as i32; // a leap second reads as :59.999…
    jiff::civil::DateTime::new(
        year,
        time.month() as i8,
        time.day() as i8,
        time.hour() as i8,
        time.minute() as i8,
        time.second() as i8,
        nanosecond,
    )
    // 29 February of a year that the clamp made common.
    .or_else(|_| jiff::civil::DateTime::new(year, time.month() as i8, 28, time.hour() as i8, 0, 0, 0))
    .unwrap_or(jiff::civil::DateTime::ZERO)
}

/// A UTC time as jiff's, held inside jiff's range the same way.
fn timestamp(time: &NaiveDateTime) -> jiff::Timestamp {
    let second = time.and_utc().timestamp().clamp(jiff::Timestamp::MIN.as_second(), jiff::Timestamp::MAX.as_second());
    jiff::Timestamp::new(second, 0).unwrap_or(jiff::Timestamp::UNIX_EPOCH)
}

impl fmt::Display for Zone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Zone::Server => f.write_str("server"),
            Zone::Named(named) => f.write_str(named.name),
        }
    }
}

impl<'de> Deserialize<'de> for Zone {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Self::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// A [`Zone`]'s offset at one moment. It carries its zone, so a `DateTime<Zone>` stays in it
/// through arithmetic (chrono rebuilds the zone from the offset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoneOffset {
    zone: Zone,
    fixed: FixedOffset,
}

impl Offset for ZoneOffset {
    fn fix(&self) -> FixedOffset {
        self.fixed
    }
}

impl fmt::Display for ZoneOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.fixed, f)
    }
}

impl TimeZone for Zone {
    type Offset = ZoneOffset;

    fn from_offset(offset: &ZoneOffset) -> Self {
        offset.zone
    }

    fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<ZoneOffset> {
        self.offset_from_local_datetime(&local.and_time(chrono::NaiveTime::MIN))
    }

    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<ZoneOffset> {
        match self {
            Zone::Server => chrono::Local.offset_from_local_datetime(local).map(|o| self.offset(o)),
            Zone::Named(named) => match named.rules.to_ambiguous_timestamp(civil(local)).offset() {
                AmbiguousOffset::Unambiguous { offset } => LocalResult::Single(self.offset(fixed(offset))),
                AmbiguousOffset::Gap { .. } => LocalResult::None,
                AmbiguousOffset::Fold { before, after } => {
                    LocalResult::Ambiguous(self.offset(fixed(before)), self.offset(fixed(after)))
                }
            },
        }
    }

    fn offset_from_utc_date(&self, utc: &NaiveDate) -> ZoneOffset {
        self.offset_from_utc_datetime(&utc.and_time(chrono::NaiveTime::MIN))
    }

    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> ZoneOffset {
        match self {
            Zone::Server => self.offset(chrono::Local.offset_from_utc_datetime(utc)),
            Zone::Named(named) => self.offset(fixed(named.rules.to_offset(timestamp(utc)))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chicago() -> Zone {
        Zone::parse("America/Chicago").unwrap()
    }

    fn naive(text: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()
    }

    fn utc(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn names_are_iana_names() {
        assert_eq!(chicago().to_string(), "America/Chicago");
        assert_eq!(Zone::parse(" UTC ").unwrap().to_string(), "UTC");
        let wrong_case = Zone::parse("america/chicago").unwrap_err().to_string();
        assert!(wrong_case.contains("did you mean `America/Chicago`?"), "{wrong_case}");
        let unknown = Zone::parse("Central").unwrap_err().to_string();
        assert!(unknown.contains("unknown time zone `Central`: give an IANA name"), "{unknown}");
        assert!(Zone::names().any(|n| n == "Europe/Amsterdam"));
        let yaml: Zone = serde_yaml_ng::from_str("Asia/Kolkata").unwrap();
        assert_eq!(yaml.describe(), "Asia/Kolkata");
        assert_eq!(Zone::Server.describe(), "the server's time zone");
        // Loaded once: the same name is the same zone.
        assert_eq!(Zone::parse("Asia/Kolkata").unwrap(), yaml);
        assert!(
            matches!((yaml, Zone::parse("Asia/Kolkata").unwrap()), (Zone::Named(a), Zone::Named(b)) if std::ptr::eq(a, b))
        );
        // jiff's stand-in for a zone it can't name isn't a zone.
        assert!(Zone::parse("Etc/Unknown").is_err());
        assert!(Zone::parse("Factory").is_err() && !Zone::names().any(|n| n == "Factory"));
        // Every listed name is taken as it's listed.
        assert!(Zone::names().count() > 400);
        assert!(Zone::names().all(|n| Zone::parse(n).is_ok()));
    }

    #[test]
    fn times_past_the_database_s_calendar_read_without_a_panic() {
        // jiff's calendar ends at 9999; chrono's doesn't. 29 February 12000 is past it and in a
        // leap year that 9999 isn't.
        let far = NaiveDate::from_ymd_opt(12000, 2, 29).unwrap().and_hms_opt(12, 0, 0).unwrap();
        assert_eq!(chicago().moment(far), far.and_utc() + chrono::Duration::hours(6));
        assert_eq!(chicago().at(far.and_utc()).offset().fix().local_minus_utc(), -6 * 3600);
    }

    #[test]
    fn a_named_zone_keeps_its_rules() {
        // Standard time (UTC-6), summer time (UTC-5): the offset follows the date.
        assert_eq!(chicago().at(utc("2026-01-15T14:00:00Z")).to_rfc3339(), "2026-01-15T08:00:00-06:00");
        assert_eq!(chicago().at(utc("2026-07-15T14:00:00Z")).to_rfc3339(), "2026-07-15T09:00:00-05:00");
        // Arithmetic across the change stays in the zone (the offset carries it).
        let before = chicago().at(utc("2026-03-08T07:00:00Z")); // 01:00 CST
        assert_eq!((before + chrono::Duration::hours(2)).to_rfc3339(), "2026-03-08T04:00:00-05:00");
    }

    #[test]
    fn moments_across_daylight_saving() {
        // 2026-03-08 02:00-03:00 doesn't happen in Chicago: 02:30 is read as 03:00 CDT.
        assert_eq!(chicago().moment(naive("2026-03-08 02:30")), utc("2026-03-08T08:00:00Z"));
        // 2026-11-01 01:00-02:00 happens twice: the first (CDT).
        assert_eq!(chicago().moment(naive("2026-11-01 01:30")), utc("2026-11-01T06:30:00Z"));
        assert_eq!(chicago().moment(naive("2026-11-01 09:00")), utc("2026-11-01T15:00:00Z"));
    }

    #[test]
    fn the_rules_are_the_databases_latest() {
        // British Columbia kept summer time from 1 November 2026 (IANA 2026 releases); chrono-tz,
        // which 1.0.2 replaced, still had it falling back to -08:00.
        let vancouver = Zone::parse("America/Vancouver").unwrap();
        assert_eq!(vancouver.at(utc("2026-12-15T20:00:00Z")).to_rfc3339(), "2026-12-15T13:00:00-07:00");
        // Morocco: +00:00 from 20 September 2026.
        let casablanca = Zone::parse("Africa/Casablanca").unwrap();
        assert_eq!(casablanca.at(utc("2026-10-15T12:00:00Z")).to_rfc3339(), "2026-10-15T12:00:00+00:00");
    }
}
