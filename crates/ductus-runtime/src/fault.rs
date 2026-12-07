//! Why something failed, in two texts (0.9.5).
//!
//! An error on a message's path can quote the message: what the code threw, the receiver's
//! answer, a database's complaint about a value. `full` is that text, kept with the message and
//! shown to those who may read it (the `payloads` permission). `plain` can't quote it, by how it's
//! made (our own words, a status code, a place in the code), and is what everything else says:
//! health summaries, alerts and their emails, the engine's log, the state kept across restarts.

use ductus_core::ConsoleLevel;
use ductus_core::console::Consoles;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    plain: String,
    /// None: the same as `plain`.
    full: Option<String>,
}

impl Fault {
    /// A text that can't hold anything of a message: the engine's own words, a connection's or
    /// the operating system's error.
    pub fn plain(text: impl Into<String>) -> Self {
        Self { plain: text.into(), full: None }
    }

    /// `full` may quote the message (interface code or another system wrote it); `plain` says what
    /// it can without.
    pub fn quoting(plain: impl Into<String>, full: impl Into<String>) -> Self {
        Self { plain: plain.into(), full: Some(full.into()) }
    }

    /// For everyone: the log, alerts, health.
    pub fn for_everyone(&self) -> &str {
        &self.plain
    }

    /// For the message's own record.
    pub fn full(&self) -> &str {
        self.full.as_deref().unwrap_or(&self.plain)
    }

    /// With `before` in front of both.
    pub fn after(&self, before: &str) -> Self {
        Self { plain: format!("{before}{}", self.plain), full: self.full.as_ref().map(|f| format!("{before}{f}")) }
    }

    /// For the engine's log: in full where `interface`'s `console` level is `debug` (a development
    /// environment, or `ductus console <interface> debug`), since the code's own lines are written
    /// there whatever they hold.
    pub fn logged(&self, consoles: &Consoles, interface: &str) -> &str {
        match consoles.of(Some(interface)) {
            ConsoleLevel::Debug => self.full(),
            _ => &self.plain,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_debug_console_logs_the_full_text() {
        let f = Fault::quoting("HTTP 400", "HTTP 400: no patient SMITH").after("gave up after 3 attempts: ");
        assert_eq!(f.for_everyone(), "gave up after 3 attempts: HTTP 400");
        assert_eq!(f.full(), "gave up after 3 attempts: HTTP 400: no patient SMITH");
        for level in [ConsoleLevel::Info, ConsoleLevel::Warn, ConsoleLevel::Off] {
            assert_eq!(f.logged(&Consoles::new(level), "adt"), f.for_everyone());
        }
        assert_eq!(f.logged(&Consoles::new(ConsoleLevel::Debug), "adt"), f.full());
        assert_eq!(Fault::plain("refused").full(), "refused");
    }
}
