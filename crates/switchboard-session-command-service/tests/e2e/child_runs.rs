//! Running the crash child, reading the effects it forced, and reopening its log in-process as
//! the next Router run.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use switchboard_session_calls::{CommandAction, CommandEnding, RequestStatusOutcome};
use switchboard_session_ports::VerifiedReadPrincipal;
use workspace_ids::RequestId;

use crate::support::command_rig::{Rig, TestSession, driver, person, request_id, workspace};
use crate::support::made_up_agent::MadeUpAgent;

/// The crash child's run: its folder and effects file, kept for the reopen.
pub struct KilledRun {
    pub folder: Arc<tempfile::TempDir>,
    effects: PathBuf,
}

/// Runs `scenario` in the child until it aborts at `kill_at`. Fails loudly when the child
/// finished instead: the kill point was never reached.
pub fn kill_child(scenario: &str, kill_at: &str) -> KilledRun {
    let folder = Arc::new(tempfile::tempdir().expect("folder"));
    let effects = folder.path().join("effects.log");
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_session-command-child"))
        .env("COMMAND_CHILD_FOLDER", folder.path())
        .env("COMMAND_CHILD_EFFECTS", &effects)
        .env("COMMAND_CHILD_SCENARIO", scenario)
        .env("COMMAND_CHILD_KILL_AT", kill_at)
        .status()
        .expect("the child ran");
    assert!(
        !status.success(),
        "{scenario} never reached {kill_at}: the child finished ({status})"
    );
    KilledRun { folder, effects }
}

impl KilledRun {
    /// Every effect the child's agent and Central forced before the kill.
    pub fn effects(&self) -> Vec<String> {
        read_lines(&self.effects)
    }

    /// The next Router run on the same log, with a fresh made-up agent counting its calls.
    pub async fn reopen(&self) -> (Rig, TestSession) {
        let rig = Rig::open_existing(Arc::clone(&self.folder), MadeUpAgent::default()).await;
        let session = rig.adopt_session("killed");
        (rig, session)
    }
}

fn read_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|text| text.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The child's sender and its first request id.
pub fn sender() -> VerifiedReadPrincipal {
    driver(person(2), &workspace(1))
}

pub fn first_request() -> RequestId {
    request_id(1)
}

/// Asks what happened to the child's request.
pub async fn ask(rig: &Rig, session: &TestSession) -> RequestStatusOutcome {
    rig.outcome(&sender(), session, &first_request()).await
}

/// Sends the child's request again, with the same content.
pub async fn resend(rig: &Rig, session: &TestSession, action: CommandAction) -> CommandEnding {
    rig.ending(&sender(), rig.command(session, &first_request(), action))
        .await
}
