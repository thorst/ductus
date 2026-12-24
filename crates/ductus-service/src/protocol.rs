//! What the launcher and an engine say to each other: one JSON value per line, over two pipes the
//! engine inherits (`DUCTUS_LAUNCHER`). Not a named pipe: nobody else can open these.
//!
//! The launcher may be years older than the engine it runs. So these only gain messages and
//! fields, never change or lose one, and a line a side doesn't know is skipped.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

/// The variable that names the pipes' handles in the engine: `<read from>,<write to>`.
pub const PIPES: &str = "DUCTUS_LAUNCHER";

/// An engine that said `WATCHDOG=1` once and then stops saying it for this long is hung: the
/// launcher (1.1.0 on) ends it and starts it again, as after a crash (systemd's `WatchdogSec=30`
/// in the Linux package's unit). The engine says it every third of this.
pub const WATCHDOG: Duration = Duration::from_secs(30);

/// The engine → the launcher.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToLauncher {
    /// Keep this listening socket (duplicated for the launcher's process: `sockets::duplicate`).
    Store { name: String, socket: String },
    /// Close the copy kept under this name.
    Remove { name: String },
    /// systemd's words (`sd_notify`): `READY=1` (it runs), `STOPPING=1`, `MAINPID=<pid>` (the
    /// engine started beside this one is the service's from now on), `EXIT_STATUS=<code>` (it ends
    /// by itself with this code: an end without it is a crash), `WATCHDOG=1` (it still works:
    /// `WATCHDOG`; a launcher before 1.1.0 skips it).
    Notify(String),
    /// Start the engine now installed beside this one, on copies of the sockets kept.
    StartSuccessor,
    /// End the one started, which hasn't taken over.
    StopSuccessor,
    /// For the other engine, passed on as it is.
    Peer(Value),
}

/// The launcher → an engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToEngine {
    /// The first line: the launcher's process and version, whether another engine runs that this
    /// one takes over from, and the sockets kept, each duplicated for this engine's process.
    Hello { pid: u32, version: String, takeover: bool, sockets: Vec<(String, String)> },
    /// The service manager asks the service to stop. `on_purpose`: a person or the installer did,
    /// not Windows shutting down.
    Stop { on_purpose: bool },
    /// A control the service manager passed on (`sc.exe control Ductus <code>`): 6 is paramchange.
    Control(u32),
    /// `StartSuccessor`: it started, from this file.
    Successor { pid: u32, engine: String },
    /// `StartSuccessor`: it couldn't be started.
    SuccessorFailed(String),
    /// The engine started beside this one ended before it took over: how.
    SuccessorEnded(String),
    /// From the other engine.
    Peer(Value),
    /// The engine this one takes over from ended.
    PeerGone,
}

/// A value as a line, and back (None: a line this version doesn't know).
pub fn line<T: Serialize>(value: &T) -> String {
    let mut line = serde_json::to_string(value).expect("plain values");
    line.push('\n');
    line
}

pub fn read<T: for<'de> Deserialize<'de>>(line: &str) -> Option<T> {
    serde_json::from_str(line).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words as released: a launcher of 1.0 runs under every later engine, so a line here never
    /// changes. Add new ones below.
    #[test]
    fn the_words_stay_as_they_were_released() {
        let engine = [
            (
                ToLauncher::Store { name: "tcp-0.0.0.0-2575".into(), socket: "00ff".into() },
                r#"{"store":{"name":"tcp-0.0.0.0-2575","socket":"00ff"}}"#,
            ),
            (ToLauncher::Remove { name: "tcp-a-1".into() }, r#"{"remove":{"name":"tcp-a-1"}}"#),
            (ToLauncher::Notify("READY=1".into()), r#"{"notify":"READY=1"}"#),
            (ToLauncher::StartSuccessor, r#""start_successor""#),
            (ToLauncher::StopSuccessor, r#""stop_successor""#),
            (ToLauncher::Peer(serde_json::json!({ "ready": 1 })), r#"{"peer":{"ready":1}}"#),
            // 1.1.0
            (ToLauncher::Notify("WATCHDOG=1".into()), r#"{"notify":"WATCHDOG=1"}"#),
        ];
        for (value, text) in engine {
            assert_eq!(line(&value), format!("{text}\n"));
            assert_eq!(read(text), Some(value));
        }
        let launcher = [
            (
                ToEngine::Hello {
                    pid: 7,
                    version: "1.0.0".into(),
                    takeover: true,
                    sockets: vec![("tcp-a-1".into(), "00".into())],
                },
                r#"{"hello":{"pid":7,"version":"1.0.0","takeover":true,"sockets":[["tcp-a-1","00"]]}}"#,
            ),
            (ToEngine::Stop { on_purpose: true }, r#"{"stop":{"on_purpose":true}}"#),
            (ToEngine::Control(128), r#"{"control":128}"#),
            (
                ToEngine::Successor { pid: 8, engine: r"C:\x.exe".into() },
                r#"{"successor":{"pid":8,"engine":"C:\\x.exe"}}"#,
            ),
            (ToEngine::SuccessorFailed("why".into()), r#"{"successor_failed":"why"}"#),
            (ToEngine::SuccessorEnded("exit code 1".into()), r#"{"successor_ended":"exit code 1"}"#),
            (ToEngine::Peer(serde_json::json!("x")), r#"{"peer":"x"}"#),
            (ToEngine::PeerGone, r#""peer_gone""#),
        ];
        for (value, text) in launcher {
            assert_eq!(line(&value), format!("{text}\n"));
            assert_eq!(read(text), Some(value));
        }
    }

    #[test]
    fn a_word_from_a_later_version_is_skipped_and_a_new_field_ignored() {
        assert_eq!(read::<ToLauncher>(r#"{"dance":{"how":"well"}}"#), None);
        assert_eq!(
            read::<ToLauncher>(r#"{"remove":{"name":"a","why":"new"}}"#),
            Some(ToLauncher::Remove { name: "a".into() })
        );
    }
}
