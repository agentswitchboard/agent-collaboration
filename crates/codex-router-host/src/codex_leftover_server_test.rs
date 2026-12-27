//! What answers on an account's socket before its server starts.
use super::*;
use crate::{
    ProcessGroupChild,
    codex_stand_in_test_support::{Event, StandInCodex, StandInServer, drive},
};
use router_clock::ManualClock;
use std::path::PathBuf;
use tokio::process::Command;

struct Rig {
    _root: tempfile::TempDir,
    codex: StandInCodex,
    socket: PathBuf,
    clock: ManualClock,
}

impl Rig {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let codex = StandInCodex::install(&home, &root.path().join("c.sock"));
        Self {
            socket: root.path().join("s.sock"),
            codex,
            clock: ManualClock::new("2026-12-26T12:00:00Z".parse().unwrap()),
            _root: root,
        }
    }
    fn command(&self) -> Command {
        let mut command = Command::new(&self.codex.executable);
        command
            .args(["app-server", "--listen"])
            .arg(format!("unix://{}", self.socket.display()))
            .env("CODEX_HOME", self.codex.executable.parent().unwrap())
            .kill_on_drop(true);
        command
    }
    /// A server in a group of its own, as a Host starts it.
    async fn leftover(&self) -> (ProcessGroupChild, StandInServer) {
        let child = ProcessGroupChild::spawn(&mut self.command()).unwrap();
        let mut server = self.codex.next_server().await;
        server.listen().await;
        (child, server)
    }
    /// It is ended and gone when this answers. The clock stands still until the server was
    /// told, because a real program is slower than an injected clock.
    async fn is_ended(&self, mut child: ProcessGroupChild, server: &mut StandInServer) {
        let mut end = Box::pin(end_leftover_server(&self.socket, &self.clock));
        tokio::select! {
            early = &mut end => panic!("it ended before the server was told: {early:?}"),
            _ = server.until(|event| *event == Event::ToldToStop) => {}
        }
        let end = drive(&self.clock, LOOK, end);
        let (ended, exited) = tokio::join!(end, child.wait());
        assert_eq!(ended, Ok(()));
        exited.unwrap();
        assert!(tokio::net::UnixStream::connect(&self.socket).await.is_err());
    }
}

#[tokio::test]
async fn a_server_that_a_killed_host_left_is_ended() {
    let rig = Rig::new();
    let (child, mut server) = rig.leftover().await;
    rig.is_ended(child, &mut server).await;
    assert_eq!(server.told_to_stop, 1);
}

#[tokio::test]
async fn a_leftover_that_still_works_is_killed_after_its_grace() {
    let rig = Rig::new();
    let (child, mut server) = rig.leftover().await;
    server.thread("one", true).await;
    let started = rig.clock.monotonic_now();
    rig.is_ended(child, &mut server).await;
    let waited = rig.clock.monotonic_now().saturating_duration_since(started);
    assert!(waited >= GRACE, "{waited:?}");
}

/// It is in the group of the script that started it.
#[tokio::test]
async fn a_server_in_the_group_of_another_program_is_left_alone() {
    let rig = Rig::new();
    let _child = rig.command().spawn().unwrap();
    let mut server = rig.codex.next_server().await;
    server.listen().await;
    let refused = end_leftover_server(&rig.socket, &rig.clock).await;
    assert_eq!(refused, Err(IN_USE.to_owned()));
    // It still answers.
    server.thread("one", false).await;
}

#[tokio::test]
async fn a_socket_that_nobody_answers_on_is_no_leftover() {
    let rig = Rig::new();
    assert_eq!(end_leftover_server(&rig.socket, &rig.clock).await, Ok(()));
    drop(tokio::net::UnixListener::bind(&rig.socket).unwrap());
    assert!(rig.socket.exists());
    assert_eq!(end_leftover_server(&rig.socket, &rig.clock).await, Ok(()));
}
