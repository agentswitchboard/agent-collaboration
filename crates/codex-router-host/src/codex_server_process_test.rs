//! A managed server's process, with a real program that a test controls.
use super::*;
use crate::codex_stand_in_test_support::{Event, StandInCodex, StandInServer};
use router_clock::ManualClock;

struct Rig {
    _root: tempfile::TempDir,
    clock: Arc<ManualClock>,
    tasks: TaskTracker,
    endpoint_stops: CancellationToken,
    process: CodexServerProcess,
    server: StandInServer,
}

/// A server with a running turn.
async fn working_server() -> Rig {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let codex = StandInCodex::install(&home, &root.path().join("c.sock"));
    let clock = Arc::new(ManualClock::new("2026-12-26T12:00:00Z".parse().unwrap()));
    let tasks = TaskTracker::new();
    let endpoint_stops = CancellationToken::new();
    let endpoint = format!("unix://{}", root.path().join("s.sock").display());
    let command = ChildCommandSpec::new(codex.executable.clone())
        .with_arguments(["app-server".to_owned(), "--listen".to_owned(), endpoint])
        .with_complete_environment(vec![("CODEX_HOME".into(), home.into())])
        .with_output(crate::ChildOutput::Null);
    let process =
        CodexServerProcess::start(&command, clock.clone(), &tasks, endpoint_stops.clone());
    let mut server = codex.next_server().await;
    server.thread("one", true).await;
    Rig {
        _root: root,
        clock,
        tasks,
        endpoint_stops,
        process: process.unwrap(),
        server,
    }
}

impl Rig {
    /// The server has a turn to finish, so it does not end by itself after its signal.
    async fn told_once(&mut self) {
        let told = self.server.until(|event| *event == Event::ToldToStop);
        told.await;
        assert!(!self.process.is_gone());
    }
    async fn killed_after_its_grace(mut self) {
        self.told_once().await;
        let kill_at = self.clock.monotonic_now() + END_GRACE;
        self.clock.not_due_check_now(kill_at).await;
        assert!(!self.process.is_gone());
        self.clock.advance(END_GRACE).unwrap();
        self.process.gone().await;
        assert_eq!(self.server.rest().await, []);
    }
}

/// Codex cuts its turns off on a second signal. However often it is asked, and however
/// long its turn runs, it gets one.
#[tokio::test]
async fn a_server_that_is_asked_to_finish_gets_one_signal_and_ends_its_turn() {
    let mut rig = working_server().await;
    rig.process.finish_turns();
    rig.told_once().await;
    rig.process.finish_turns();
    rig.process.clone().finish_turns();
    rig.clock.advance(Duration::from_secs(86_400)).unwrap();
    // It still answers, so it still works.
    rig.server.thread("two", true).await;
    assert!(!rig.process.is_gone());
    rig.server.thread("two", false).await;
    rig.server.thread("one", false).await;
    rig.process.gone().await;
    assert_eq!(rig.server.rest().await, []);
    rig.tasks.close();
    rig.tasks.wait().await;
}

#[tokio::test]
async fn a_server_that_is_told_to_end_is_killed_when_its_grace_is_over() {
    let rig = working_server().await;
    rig.process.end();
    rig.killed_after_its_grace().await;
}

/// Its endpoint stops while a sign-in waits for the server's last turn.
#[tokio::test]
async fn the_endpoints_stop_ends_a_server_that_finishes_its_turns() {
    let mut rig = working_server().await;
    rig.process.finish_turns();
    rig.told_once().await;
    rig.endpoint_stops.cancel();
    let kill_at = rig.clock.monotonic_now() + END_GRACE;
    rig.clock.not_due_check_now(kill_at).await;
    rig.clock.advance(END_GRACE).unwrap();
    rig.process.gone().await;
    assert_eq!(rig.server.rest().await, [], "no second signal");
}

/// A start that is given up drops the only handle there is.
#[tokio::test]
async fn a_server_that_nobody_holds_is_ended() {
    let mut rig = working_server().await;
    let gone = rig.process.gone.clone();
    drop(rig.process);
    rig.server.until(|event| *event == Event::ToldToStop).await;
    rig.clock
        .not_due_check_now(rig.clock.monotonic_now() + END_GRACE)
        .await;
    rig.clock.advance(END_GRACE).unwrap();
    gone.cancelled().await;
}
