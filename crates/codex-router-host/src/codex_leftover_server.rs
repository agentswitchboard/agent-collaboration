//! A Codex server that a killed Host left on an account's socket. The account's folder is the
//! Router's alone and one Host runs at a time, so a server that still answers there is a
//! leftover, and a second one could not start beside it.
use router_clock::RuntimeClock;
use rustix::process::{Pid, Signal};
use std::{path::Path, time::Duration};

const LOOK: Duration = Duration::from_millis(50);
/// Nobody waits for the turns of a server whose Host is gone.
const GRACE: Duration = Duration::from_millis(750);

const IN_USE: &str = "the account's Codex server is in use by another program on this Mac";

/// End the server that answers on `socket`, if one does, and wait until it is gone.
pub(crate) async fn end_leftover_server(
    socket: &Path,
    clock: &dyn RuntimeClock,
) -> Result<(), String> {
    let Ok(connection) = tokio::net::UnixStream::connect(socket).await else {
        return Ok(());
    };
    let owner = connection.peer_cred().map_err(|error| error.to_string())?;
    drop(connection);
    let server = owner.pid().and_then(Pid::from_raw).ok_or(IN_USE)?;
    // A Host gives its server a group of its own. A program in somebody else's group, such
    // as one that a script started, is not ended. A person's terminal gives a program a group
    // of its own too, and that one is ended: this folder is the Router's alone.
    let leads_its_group = rustix::process::getpgid(Some(server)) == Ok(server);
    if owner.uid() != rustix::process::geteuid().as_raw() || !leads_its_group {
        return Err(IN_USE.to_owned());
    }
    tracing::warn!("ending a Codex server that an earlier Host left on an account");
    let kill_at = clock.monotonic_now() + GRACE;
    let mut signal = Signal::TERM;
    loop {
        // An error says that nobody is left in the group.
        if rustix::process::kill_process_group(server, signal).is_err() {
            return Ok(());
        }
        loop {
            if rustix::process::test_kill_process_group(server).is_err() {
                return Ok(());
            }
            if signal == Signal::TERM && clock.monotonic_now() >= kill_at {
                signal = Signal::KILL;
                break;
            }
            clock.sleep_for(LOOK).await;
        }
    }
}

#[cfg(test)]
#[path = "codex_leftover_server_test.rs"]
mod tests;
