//! Cuts inside one of the log's saves (V29). A kill point `<save>:<fault point>` names the save
//! the child is making, which the child opens and closes around the work that makes it, and the
//! log's fault point inside that save where the process is stopped. The marker names both, so
//! no other save's fault point can pass for the cut.

use std::sync::Mutex;

use switchboard_session_command_service::CommandStep;
use switchboard_session_log::{SessionLogFaultPoint, SessionLogProbe};

/// The receipt and the claim of a prompt that acts at once, saved together (R61).
pub const CLAIM_SAVE: &str = "ClaimSave";
/// The placement and the user message, saved together (R71).
pub const PLACEMENT_SAVE: &str = "PlacementSave";
/// A pull-back's receipt, entry change and ending (R60, R67).
pub const PULL_BACK_SAVE: &str = "PullBackSave";
/// The startup repair, the restart's pause of the waiting prompts included (R40, D35).
pub const RESTART_REPAIR: &str = "RestartRepair";

/// The save the child is making now, if any.
static OPEN_SAVE: Mutex<Option<&'static str>> = Mutex::new(None);

pub fn open_save(save: &'static str) {
    *OPEN_SAVE.lock().expect("open save") = Some(save);
}

pub fn close_save() {
    *OPEN_SAVE.lock().expect("open save") = None;
}

/// Follows the command's steps: a save ends at the step that reports it flushed, and the
/// placement save begins once the agent has answered.
pub fn follow_step(step: CommandStep) {
    match step {
        CommandStep::ReceiptFlushed
        | CommandStep::ClaimFlushed
        | CommandStep::PlacementFlushed
        | CommandStep::QueueChangeFlushed => close_save(),
        CommandStep::AgentAnswered => open_save(PLACEMENT_SAVE),
        CommandStep::BodyFlushed
        | CommandStep::PromptBodyRead
        | CommandStep::StopClaimSaveFailed
        | CommandStep::TurnEndSubscribed
        | CommandStep::QueueRecordingFailed
        | CommandStep::TitleFlushed
        | CommandStep::ForkAnswered
        | CommandStep::ForkRegistered
        | CommandStep::ForkReceiptChecked => {}
    }
}

/// The log probe for `kill_at` when it names a save and a fault point: it stops the process the
/// first time that save reaches that point.
pub fn probe(kill_at: &str) -> Option<SessionLogProbe> {
    let (save, point) = kill_at.split_once(':')?;
    let (save, point) = (save.to_owned(), point.to_owned());
    Some(Box::new(move |reached: SessionLogFaultPoint| {
        let open = *OPEN_SAVE.lock().expect("open save");
        if open == Some(save.as_str()) && format!("{reached:?}") == point {
            super::abort_at(&format!("{save}:{point}"));
        }
    }))
}
