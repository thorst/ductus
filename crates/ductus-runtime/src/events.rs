//! Log lines the Windows service also writes to the Event Log (`ductus-cli`'s `service::eventlog`
//! picks them out by message, each with its own event ID): named here so a reworded line can't
//! silently stop reaching it.

/// The engine is up (every interface and the API).
pub const STARTED: &str = "started";
/// A standby waits to take over (1.2.10, `ductus run --standby`): before its start, and again
/// after a start found the interfaces run (field `environment`).
pub const STANDING_BY: &str = "standby: waiting until nothing runs this environment (no API or listener until then)";
/// A stop finished what was in hand.
pub const STOPPED: &str = "stopped";
/// A stop gave up waiting for the messages in hand (its message goes on with the limit).
pub const STOP_TIMED_OUT: &str = "still finishing after";
/// A second stop request cut the stop short.
pub const STOP_CUT_SHORT: &str =
    "asked again: stopping now; the messages in hand are processed again at the next start";
/// How the last run on this host ended, when it didn't stop cleanly.
pub const PREVIOUS_RUN_UNCLEAN: &str = "the last run of the engine on this host did not stop cleanly (it was killed, crashed or lost power); messages in hand are processed again, as the delivery guarantee says";
/// The runaway guard stopped an interface.
pub const INTERFACE_STOPPED: &str =
    "interface stopped: its messages wait until the code is fixed and the engine restarted";
/// An alert changed (fields `kind`: fired, escalated, …, and `severity`).
pub const ALERT: &str = "alert";
/// The stall detector found the engine's scheduler stopped (`stall.rs`; field `stalled_s`, and the
/// report on the next lines).
pub const STALLED: &str =
    "the engine's scheduler stopped running: what it was doing follows (a hang the watchdog ends unless it runs again)";
/// A stall ended before the watchdog acted (field `stalled_s`).
pub const STALL_ENDED: &str =
    "the engine's scheduler runs again after a stall: if it recurs, send us the stall report (`ductus report hang`)";
/// The last run was ended by the watchdog for hanging (`hangs.rs`; fields `hung_at`, `recent`,
/// `stall_report`).
pub const PREVIOUS_RUN_HUNG: &str = "the last run of the engine hung and the service ended it; messages in hand are processed again. A hang is a defect: send us the report (`ductus report hang`)";
/// The cap refused the start (`hangs::HungTooOften`).
pub const HUNG_TOO_OFTEN: &str = "the engine was ended for hanging too often";
