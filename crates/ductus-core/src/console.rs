//! Which of interface code's `console` lines reach the engine's log now: the environment's
//! `console:`, and an interface's own level for a while (`ductus console adt-in debug --for 15m`,
//! 0.9.5), which ends by itself.

use crate::ConsoleLevel;
use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// One interface's level for a while.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Momentary {
    pub level: ConsoleLevel,
    pub since: DateTime<Utc>,
    pub until: DateTime<Utc>,
    /// Who asked for it.
    pub by: String,
    pub reason: Option<String>,
}

impl Momentary {
    /// `level` from now, for `lasting`.
    pub fn new(level: ConsoleLevel, lasting: std::time::Duration, by: &str, reason: Option<String>) -> Self {
        let since = Utc::now();
        Self { level, since, until: since + lasting, by: by.to_string(), reason }
    }
}

/// The engine's `console` levels, shared by every thread that runs interface code. In memory
/// only: a restart ends every momentary level, which is the safe way round. Nothing runs to end
/// one; a level past its end is read as none.
#[derive(Debug, Default)]
pub struct Consoles {
    environment: RwLock<ConsoleLevel>,
    /// Whether `momentary` has had an entry since it was last empty: a line costs one load when
    /// nobody raised anything.
    any: AtomicBool,
    momentary: RwLock<HashMap<String, Momentary>>,
}

impl Consoles {
    pub fn new(environment: ConsoleLevel) -> Self {
        Self { environment: RwLock::new(environment), ..Default::default() }
    }

    /// The environment's `console:`.
    pub fn environment(&self) -> ConsoleLevel {
        *self.environment.read().unwrap_or_else(|e| e.into_inner())
    }

    /// The environment's `console:` changed (a deploy swapped its file).
    pub fn set_environment(&self, level: ConsoleLevel) {
        *self.environment.write().unwrap_or_else(|e| e.into_inner()) = level;
    }

    /// The level for `interface`'s lines now (None: code that runs for no one interface, a
    /// module's top level).
    pub fn of(&self, interface: Option<&str>) -> ConsoleLevel {
        interface.and_then(|i| self.momentary(i)).map_or_else(|| self.environment(), |m| m.level)
    }

    /// `interface`'s own level, while it lasts.
    pub fn momentary(&self, interface: &str) -> Option<Momentary> {
        if !self.any.load(Ordering::Acquire) {
            return None;
        }
        let all = self.momentary.read().unwrap_or_else(|e| e.into_inner());
        all.get(interface).filter(|m| m.until > Utc::now()).cloned()
    }

    /// Give `interface` a level of its own until `m.until` (replacing the one it has).
    pub fn set(&self, interface: &str, m: Momentary) {
        let mut all = self.momentary.write().unwrap_or_else(|e| e.into_inner());
        all.insert(interface.to_string(), m);
        self.any.store(true, Ordering::Release);
    }

    /// End `interface`'s own level now; answers it if it was still on.
    pub fn end(&self, interface: &str) -> Option<Momentary> {
        let mut all = self.momentary.write().unwrap_or_else(|e| e.into_inner());
        let ended = all.remove(interface).filter(|m| m.until > Utc::now());
        all.retain(|_, m| m.until > Utc::now());
        self.any.store(!all.is_empty(), Ordering::Release);
        ended
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interface_s_own_level_ends_by_itself() {
        let consoles = Consoles::new(ConsoleLevel::Warn);
        let until = |seconds| Momentary {
            level: ConsoleLevel::Debug,
            since: Utc::now(),
            until: Utc::now() + chrono::Duration::milliseconds(seconds),
            by: "ann".into(),
            reason: None,
        };
        consoles.set("adt", until(60_000));
        assert_eq!(consoles.of(Some("adt")), ConsoleLevel::Debug);
        assert_eq!(consoles.of(Some("lab")), ConsoleLevel::Warn, "only the one named");
        assert_eq!(consoles.of(None), ConsoleLevel::Warn);
        consoles.set_environment(ConsoleLevel::Off);
        assert_eq!((consoles.of(Some("adt")), consoles.of(Some("lab"))), (ConsoleLevel::Debug, ConsoleLevel::Off));

        consoles.set("adt", until(-1)); // past its end
        assert_eq!((consoles.of(Some("adt")), consoles.momentary("adt")), (ConsoleLevel::Off, None));
        assert_eq!(consoles.end("adt"), None, "it had ended");

        consoles.set("adt", until(60_000));
        assert_eq!(consoles.end("adt").map(|m| m.by), Some("ann".into()));
        assert_eq!(consoles.of(Some("adt")), ConsoleLevel::Off);
    }
}
