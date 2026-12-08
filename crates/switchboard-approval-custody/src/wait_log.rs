//! The session log's half of an approval wait (R49): custody forces the log's record of an
//! exact wait before the link is ever offered it, and records its close.
//!
//! The log keeps only our private reference, the turn and item, the session and the local
//! state; never the offer, the answer, the agent's callback, a secret or who may answer.

use switchboard_approval_ports::WaitingRequestId;
use workspace_ids::{ApprovalRequestId, RouterRunId};

/// What a wait's open and close records name besides our private reference (R49).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WaitLogLink {
    pub turn_id: String,
    /// The agent's tool call the wait is about; `None` for an ask that names none (a form).
    pub item_id: Option<String>,
}

/// One wait whose open custody asks the log to force.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WaitLogOpen<Association> {
    /// Custody's correlation for the answer; never saved.
    pub waiting_request: WaitingRequestId,
    /// Our private reference to the request.
    pub private_ref: ApprovalRequestId,
    pub session: Association,
    pub link: WaitLogLink,
    pub router_run: RouterRunId,
}

/// One forced wait that ended on this Mac; its close names the same turn and item.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WaitLogClose {
    pub private_ref: ApprovalRequestId,
    pub link: WaitLogLink,
}

/// The log's answer to one open-force. An uncertain commit is matched by the exact record
/// before the answer is given, so only these two outcomes reach custody.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WaitForceOutcome {
    /// The record is on disk; `durable_ref` names the saved event.
    Forced { durable_ref: String },
    /// The record is not saved; the wait is never forwarded.
    NotSaved,
}

/// The log, as custody sees it. Calls never block: custody calls them outside its lock, and
/// the open's outcome arrives later through [`ApprovalWaitForceCallbacks::on_wait_forced`].
pub trait ApprovalWaitLogPort<Association>: Send + Sync {
    fn force_wait_open(&self, open: WaitLogOpen<Association>);
    fn record_wait_closed(&self, close: WaitLogClose);
}

/// Custody's side of the log's work: each open-force's outcome, and each close the log could
/// not save, are reported here.
pub trait ApprovalWaitForceCallbacks: Send + Sync {
    fn on_wait_forced(&self, waiting_request: &WaitingRequestId, outcome: WaitForceOutcome);
    /// The log could not save this close (the file was busy, full or unavailable). Custody
    /// keeps it and asks again with its next step, so an ordinary close is never forgotten.
    fn on_wait_close_not_saved(&self, close: WaitLogClose);
    /// Asks the log again, now, for every close custody keeps and every force it owes, without
    /// any step of its own. The Host calls this once on a clean stop, before the log stops.
    fn retry_unsaved_log_work(&self);
}
