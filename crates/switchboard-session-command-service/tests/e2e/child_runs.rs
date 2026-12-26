//! Running the crash child, proving it died of the abort at the requested step, reading the
//! effects it forced, and reopening its log in-process as the next Router run.

use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::Arc;

use switchboard_session_calls::{
    CommandAction, CommandEnding, RequestStanding, RequestStatusOutcome,
};
use switchboard_session_log::{
    CommandEvent, QueuePauseReason, SessionLogEventPayload, WaitingEntry, WaitingState,
};
use switchboard_session_ports::VerifiedReadPrincipal;
use workspace_ids::RequestId;

use crate::support::command_rig::{
    Rig, TestSession, driver, person, request_id, saved_commands, workspace,
};
use crate::support::made_up_agent::MadeUpAgent;

/// The signal `std::process::abort` raises on macOS and Linux.
#[cfg(unix)]
const SIGABRT: i32 = 6;

/// The crash child's log folder and the files it forces there, kept for the reopen.
pub struct KilledRun {
    pub folder: Arc<tempfile::TempDir>,
}

/// Runs `scenario` in a child on a new log until it aborts at `kill_at`.
pub fn kill_child(scenario: &str, kill_at: &str) -> KilledRun {
    let run = KilledRun {
        folder: Arc::new(tempfile::tempdir().expect("folder")),
    };
    run.kill_again(scenario, kill_at);
    run
}

impl KilledRun {
    /// Runs `scenario` in another child on this run's log until it aborts at `kill_at`, as the
    /// next Router run killed in its turn.
    pub fn kill_again(&self, scenario: &str, kill_at: &str) {
        self.run_child(scenario, kill_at, &[], &[]);
    }

    /// Runs `scenario` in a child on a new log with forcing turned off on its writer
    /// connection before any save (V36's sensitivity control), until it aborts at `kill_at`.
    pub fn kill_unforced(scenario: &str, kill_at: &str) -> Self {
        let run = Self {
            folder: Arc::new(tempfile::tempdir().expect("folder")),
        };
        run.run_child(scenario, kill_at, &[], &["--unforced-control"]);
        run
    }

    /// A child asks `questions` times what happened to its first request, forcing each answer,
    /// and is killed after the last.
    pub fn ask_in_child(&self, questions: usize) {
        let answers = self.file("answers.log");
        let questions = questions.to_string();
        self.run_child(
            "ask",
            "AfterQuestions",
            &[
                ("COMMAND_CHILD_ANSWERS", answers.as_os_str()),
                ("COMMAND_CHILD_QUESTIONS", std::ffi::OsStr::new(&questions)),
            ],
            &[],
        );
    }

    /// Fails loudly unless the child died of the abort and its marker names exactly `kill_at`:
    /// a child that finished, panicked or aborted elsewhere never passes for the kill.
    fn run_child(
        &self,
        scenario: &str,
        kill_at: &str,
        extra: &[(&str, &std::ffi::OsStr)],
        arguments: &[&str],
    ) {
        let marker = self.file("kill-marker");
        match std::fs::remove_file(&marker) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("the last run's marker stays: {error}"),
        }
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_session-command-child"));
        child
            .env("COMMAND_CHILD_FOLDER", self.folder.path())
            .env("COMMAND_CHILD_EFFECTS", self.file("effects.log"))
            .env("COMMAND_CHILD_MARKER", &marker)
            .env("COMMAND_CHILD_DURABILITY", self.file("writer-durability"))
            .env(
                "COMMAND_CHILD_POST_COMMIT",
                self.file("post-commit-durability"),
            )
            .env("COMMAND_CHILD_SCENARIO", scenario)
            .env("COMMAND_CHILD_KILL_AT", kill_at)
            .args(arguments);
        for (name, value) in extra {
            child.env(name, value);
        }
        let status = child.status().expect("the child ran");
        assert_aborted(status, scenario, kill_at);
        let reached = std::fs::read_to_string(&marker).unwrap_or_default();
        assert_eq!(
            reached, kill_at,
            "{scenario}: the child must die at {kill_at}, and its marker names {reached:?}"
        );
    }

    fn file(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    pub fn log_path(&self) -> PathBuf {
        self.file("session-log.sqlite")
    }

    /// Every effect the children's agent and Central forced before their kills.
    pub fn effects(&self) -> Vec<String> {
        read_lines(&self.file("effects.log"))
    }

    /// Every status answer the asking children forced, in order.
    pub fn answers(&self) -> Vec<String> {
        read_lines(&self.file("answers.log"))
    }

    /// The durability settings the last killed child's own writer connection reported when the
    /// child opened it.
    pub fn writer_durability(&self) -> Vec<String> {
        read_lines(&self.file("writer-durability"))
    }

    /// The settings the last `durable` child's writer connection reported right after the save
    /// it committed, read on that connection.
    pub fn post_commit_durability(&self) -> Vec<String> {
        read_lines(&self.file("post-commit-durability"))
    }

    /// The next Router run on the same log, with a fresh made-up agent counting its calls.
    pub async fn reopen(&self) -> (Rig, TestSession) {
        let rig = Rig::open_existing(Arc::clone(&self.folder), MadeUpAgent::default()).await;
        let session = rig.adopt_session("killed").await;
        (rig, session)
    }
}

#[cfg(unix)]
fn assert_aborted(status: ExitStatus, scenario: &str, kill_at: &str) {
    use std::os::unix::process::ExitStatusExt as _;
    assert_eq!(
        status.signal(),
        Some(SIGABRT),
        "{scenario} must end by SIGABRT at {kill_at}, not {status}"
    );
}

#[cfg(not(unix))]
fn assert_aborted(status: ExitStatus, scenario: &str, kill_at: &str) {
    assert!(
        !status.success(),
        "{scenario} never reached {kill_at}: the child finished ({status})"
    );
}

fn read_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|text| text.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The child's sender and its request ids.
pub fn sender() -> VerifiedReadPrincipal {
    driver(person(2), &workspace(1))
}

pub fn first_request() -> RequestId {
    request_id(1)
}

pub fn second_request() -> RequestId {
    request_id(2)
}

/// Asks what happened to the child's first request.
pub async fn ask(rig: &Rig, session: &TestSession) -> RequestStatusOutcome {
    rig.outcome(&sender(), session, &first_request()).await
}

/// Sends the child's first request again, with the same content.
pub async fn resend(rig: &Rig, session: &TestSession, action: CommandAction) -> CommandEnding {
    resend_as(rig, session, &first_request(), action).await
}

/// The standing a status answer gives, if the request is on record.
pub fn standing(outcome: &RequestStatusOutcome) -> Option<RequestStanding> {
    match outcome {
        RequestStatusOutcome::OnRecord { standing, .. } => Some(*standing),
        _ => None,
    }
}

/// The command events among `request`'s own events in the log, in order.
pub async fn command_kinds(rig: &Rig, session: &TestSession, request: &str) -> Vec<&'static str> {
    rig.writer
        .request_events(&session.key, request)
        .await
        .expect("events")
        .iter()
        .map(|event| match &event.record.payload {
            SessionLogEventPayload::Command { command } => command.kind(),
            _ => "not a command event",
        })
        .collect()
}

/// Each waiting entry's request and state, in queue order.
pub fn entries(waiting: &[WaitingEntry]) -> Vec<(RequestId, WaitingState)> {
    waiting
        .iter()
        .map(|entry| (entry.request_id.clone(), entry.state))
        .collect()
}

/// How many restart pauses (D35) the killed session's log file holds, read without repair.
pub async fn restart_pauses(path: &Path) -> usize {
    saved_commands(path, "killed")
        .await
        .iter()
        .filter(|command| {
            matches!(
                command,
                CommandEvent::QueuePaused {
                    waiting_reason: Some(switchboard_session_payloads::WaitingReason::Restarted),
                    reason: QueuePauseReason::Restart
                }
            )
        })
        .count()
}

/// Sends the child's request `request` again, with the same content.
pub async fn resend_as(
    rig: &Rig,
    session: &TestSession,
    request: &RequestId,
    action: CommandAction,
) -> CommandEnding {
    rig.ending(&sender(), rig.command(session, request, action))
        .await
}
