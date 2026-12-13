//! `ductus-service.exe`: what Windows' service manager runs. It starts the engine (`ductus.exe run
//! --service`) as a child process and stays while engines come and go, so an upgrade, a deploy and
//! a crash don't close the ports senders connect to.
//!
//! **It is to the engine on Windows what systemd is on Linux**, and the engine speaks to it in the
//! same terms (`ductus_runtime::systemd`):
//! - it keeps a copy of every listening socket (systemd's file descriptor store): senders wait in
//!   the kernel's backlog while no engine runs, instead of being refused;
//! - it takes `READY=1`, `STOPPING=1` and `MAINPID=`, and tells the service manager;
//! - an engine that crashes is started again on the same sockets (`launcher`).
//!
//! And what systemd has no part in: the running engine asks it to start the next one beside it (a
//! handover), and it carries their conversation, which it doesn't read (`ToLauncher::Peer`).
//!
//! **It should almost never change**: replacing this file is the one upgrade that stops the
//! service. So it knows nothing of messages, projects or the database; the words it exchanges with
//! the engine (`protocol`) only gain new ones, and either side ignores what it doesn't know.

pub mod protocol;

#[cfg(windows)]
pub mod eventlog;
#[cfg(windows)]
pub mod launcher;
#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
pub mod sockets;

/// The service's name (and the Event Log source's).
pub const NAME: &str = "Ductus";

#[cfg(test)]
mod tests {
    /// The installer replaces the launcher only when its version is higher, so a change shipped
    /// without one would never reach a server that has an older build.
    #[test]
    fn a_change_to_the_launcher_raises_its_version() {
        use sha2::Digest;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files: Vec<_> = std::fs::read_dir(dir.join("src")).unwrap().map(|f| f.unwrap().path()).collect();
        files.push(dir.join("build.rs"));
        files.sort_by_key(|p| p.file_name().unwrap().to_owned());
        let mut hash = sha2::Sha256::new();
        for file in files {
            hash.update(std::fs::read_to_string(&file).unwrap().replace("\r\n", "\n"));
        }
        let sum: String = hash.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect();
        let now = format!("{} {sum}", env!("CARGO_PKG_VERSION"));
        let recorded = std::fs::read_to_string(dir.join("launcher.sum")).unwrap_or_default();
        assert_eq!(
            recorded.trim(),
            now,
            "ductus-service changed: raise `version` in its Cargo.toml if the recorded one was released (every \
             upgrade from it then stops the service once), and write the right-hand side to launcher.sum"
        );
    }
}
