//! All agent-facing wording for the Central-backed tools.
//!
//! Every non-success answer names the state and a valid next step (R10). Each match is
//! exhaustive, so a new Central or Router variant fails to compile until it is worded here.
use central_tool_port::{
    CentralMailAnswer, CentralMailResult, ChangePosition, InvalidRequestReason, ItemRef,
    LinkRefusal, MessageCallerRefusal, MessageFrontRefusal, RemovedField, ReplyPayload,
    WorkspaceAnswer, WorkspaceReply, WorkspaceResult,
};
use item_wording::{inbox_text, item_view_text, marked_text, page_text};
use outgoing_wording::{own_pending_posts_text, request_status_text};
use switchboard_coordination_ports::{
    message_tools::{
        SESSION_NOT_ADMITTED_NEXT_STEP, SESSION_NOT_ADMITTED_STATE, UNKNOWN_SESSION_ADMIT_NEXT_STEP,
    },
    notice_tools::notice_cadence_words,
};
use switchboard_workspace_ports::link_tool_result::{LinkToolOutput, LinkToolResult};
use switchboard_workspace_ports::outgoing_write_tools::OwnPendingPosts;
use workspace_refusal_wording::{mail_refusal, workspace_refusal};

#[path = "link_answers_items.rs"]
mod item_wording;
#[path = "link_answers_outgoing.rs"]
mod outgoing_wording;
#[path = "link_answers_refusals.rs"]
mod workspace_refusal_wording;

/// One answer's state and the next step an agent can take from it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Wording {
    pub state: String,
    pub next_step: &'static str,
}

impl Wording {
    fn new(state: impl Into<String>, next_step: &'static str) -> Self {
        Self {
            state: state.into(),
            next_step,
        }
    }

    fn sentence(&self) -> String {
        format!("{}. {}", self.state, self.next_step)
    }
}

/// Pairs a tool's result with its wording.
#[must_use]
pub fn link_tool_output(result: LinkToolResult) -> LinkToolOutput {
    let text = link_tool_text(&result);
    LinkToolOutput {
        result,
        own_pending_posts: None,
        text,
    }
}

/// A thread read's result with the caller's own pending posts beside it: Central's answer
/// first, then the posts on their way, when there are any or they could not be read.
#[must_use]
pub fn read_output_with_own_posts(
    result: LinkToolResult,
    own_pending_posts: OwnPendingPosts,
) -> LinkToolOutput {
    let mut text = link_tool_text(&result);
    if let Some(pending) = own_pending_posts_text(&own_pending_posts) {
        text = format!(
            "{text}

{pending}"
        );
    }
    LinkToolOutput {
        result,
        own_pending_posts: Some(own_pending_posts),
        text,
    }
}

fn link_tool_text(result: &LinkToolResult) -> String {
    match result {
        LinkToolResult::Answered { reply } => match reply {
            ReplyPayload::Workspace(WorkspaceReply { result, actors }) => match result {
                WorkspaceResult::Done(answer) => workspace_answer_text(answer, actors),
                undecided => workspace_result_wording(undecided)
                    .map_or_else(done, |wording| wording.sentence()),
            },
            ReplyPayload::Mail(CentralMailResult::Done(answer)) => mail_answer_text(answer),
            ReplyPayload::Mail(result) => {
                mail_result_wording(result).map_or_else(done, |wording| wording.sentence())
            }
        },
        LinkToolResult::InOutbox {
            request_id,
            flush_at,
        } => format!(
            "In outbox as request {request_id}; it leaves this Mac at {}. Check it with request_status.",
            flush_at.to_rfc3339()
        ),
        LinkToolResult::Uncertain { request_id } => Wording::new(
            format!("Uncertain: request {request_id} left this Mac and its answer was lost, so it may have applied"),
            "Check its status, or resend with the same request ID within 24 hours.",
        )
        .sentence(),
        LinkToolResult::ReadAnswerLost => Wording::new(
            "Read failed: the request left this Mac and its answer was lost",
            "Reading again is safe.",
        )
        .sentence(),
        LinkToolResult::Refused { code } => refusal_wording(code).sentence(),
        LinkToolResult::Status { request_id, status } => request_status_text(request_id, status),
    }
}

fn done() -> String {
    "Central answered.".into()
}

/// The text of a done workspace answer. Every variant is listed, so a new one fails to compile
/// until it is worded; answers whose tools have not landed keep the generic line.
fn workspace_answer_text(
    answer: &WorkspaceAnswer,
    actors: &[central_tool_port::ActorView],
) -> String {
    match answer {
        WorkspaceAnswer::OwnerDecisionProposed { entry_id } => {
            format!(
                "Proposed owner decision {entry_id}. A signed-in person can review and record it."
            )
        }
        WorkspaceAnswer::Item { item } => item_view_text(item, actors),
        WorkspaceAnswer::Page { items, next_cursor } => {
            page_text(items, next_cursor.as_ref(), |item| {
                item_view_text(item, actors)
            })
        }
        WorkspaceAnswer::Created { item, position } => changed_text("Created", item, *position),
        WorkspaceAnswer::Updated { item, position } => changed_text("Updated", item, *position),
        WorkspaceAnswer::Removed { item, position } => changed_text("Removed", item, *position),
        WorkspaceAnswer::Unchanged { item } => {
            let (kind, id) = item.kind_and_id();
            format!("Unchanged: {kind} {id} was already in that state")
        }
        WorkspaceAnswer::Inbox {
            entries,
            next_after_position,
            read_through,
        } => inbox_text(actors, entries, *next_after_position, *read_through),
        WorkspaceAnswer::Marked { scope, through } => marked_text(scope, *through),
        WorkspaceAnswer::MessageStatus { .. }
        | WorkspaceAnswer::WorkspaceCreated { .. }
        | WorkspaceAnswer::WorkspaceUpdated { .. } => done(),
        WorkspaceAnswer::References { items, next_cursor } => {
            page_text(items, next_cursor.as_ref(), item_wording::reference_text)
        }
        WorkspaceAnswer::Links { items, next_cursor } => {
            page_text(items, next_cursor.as_ref(), item_wording::link_text)
        }
    }
}

/// The text of a done mail answer. Every variant is listed, so a new one fails to compile until
/// it is worded; answers whose tools have not landed keep the generic line.
fn mail_answer_text(answer: &CentralMailAnswer) -> String {
    match answer {
        CentralMailAnswer::NoticeCadenceSet { cadence } => {
            let (name, interval) = notice_cadence_words(*cadence);
            format!("Notice cadence set: {name}. Central writes your board notices {interval}.")
        }
        CentralMailAnswer::Queued { .. }
        | CentralMailAnswer::WakeSet { .. }
        | CentralMailAnswer::WakeCancelled { .. }
        | CentralMailAnswer::AutomationSet { .. }
        | CentralMailAnswer::AutomationDisabled { .. } => done(),
    }
}

/// A write Central applied: what changed, then the change position it holds.
fn changed_text(change: &str, item: &ItemRef, position: ChangePosition) -> String {
    let (kind, id) = item.kind_and_id();
    format!("{change}: {kind} {id}\nChange: {}", position.get())
}

/// The wording of a Central workspace answer; a done answer needs none.
#[must_use]
pub fn workspace_result_wording(result: &WorkspaceResult) -> Option<Wording> {
    Some(match result {
        WorkspaceResult::Done(_) => return None,
        WorkspaceResult::Refused(reason) => workspace_refusal(reason),
        WorkspaceResult::NotFound { workspace_id, .. } => Wording::new(
            format!("Not found: Central has no such item in workspace {workspace_id}"),
            "Check the workspaceId and the item's ID, then try again.",
        ),
        WorkspaceResult::Conflict => Wording::new(
            "Conflict: Central found the request at odds with the item's current state",
            "Read the item again, then decide whether to retry.",
        ),
        WorkspaceResult::OutcomeUnknown => Wording::new(
            "Outcome unknown: Central could not say whether the request applied",
            "Read the item again before retrying.",
        ),
        WorkspaceResult::CentralUnavailable => Wording::new(
            "Central unavailable: it answered without deciding",
            "Try again shortly, or check the link.",
        ),
    })
}

/// The wording of a Central mail answer; a done answer needs none.
#[must_use]
pub fn mail_result_wording(result: &CentralMailResult) -> Option<Wording> {
    Some(match result {
        CentralMailResult::Done(_) => return None,
        CentralMailResult::Refused(reason) => mail_refusal(reason),
        CentralMailResult::Conflict => Wording::new(
            "Conflict: Central found the request at odds with what it holds",
            "Check the request's status before retrying.",
        ),
        CentralMailResult::OutcomeUnknown => Wording::new(
            "Outcome unknown: Central could not say whether the request applied",
            "Check its status before retrying.",
        ),
        CentralMailResult::CentralUnavailable => Wording::new(
            "Central unavailable: it answered without deciding",
            "Try again shortly, or check the link.",
        ),
    })
}

/// The wording of a refusal made before Central decided anything.
#[must_use]
pub fn refusal_wording(code: &LinkRefusal) -> Wording {
    match code {
        LinkRefusal::LinkBusy => Wording::new(
            "The Router link queue is full. Nothing was sent.",
            "Try again shortly.",
        ),
        LinkRefusal::SendWindowElapsed => Wording::new(
            "The send window expired. Nothing was sent.",
            "Try again shortly.",
        ),
        LinkRefusal::RunNotRegistered => Wording::new(
            "This Router run has not registered. Nothing was sent.",
            "Try again shortly.",
        ),
        LinkRefusal::CentralUnavailable => Wording::new(
            "Central unavailable: nothing was sent",
            "Try again, or check the link.",
        ),
        LinkRefusal::SessionNotAdmitted => {
            Wording::new(SESSION_NOT_ADMITTED_STATE, SESSION_NOT_ADMITTED_NEXT_STEP)
        }
        LinkRefusal::OutboxUnavailable => Wording::new(
            "Outbox unavailable: nothing was kept or sent",
            "Try again shortly; if it persists, check the Router.",
        ),
        LinkRefusal::RequestIdConflict => Wording::new(
            "Request ID conflict: this ID already names a different write",
            "Use a new request ID for a new write, or resend the original content with this ID.",
        ),
        LinkRefusal::InvalidRequest { reason } => invalid_request(reason),
        LinkRefusal::RemovedInput { field } => removed_input(*field),
        LinkRefusal::InvalidArguments => Wording::new(
            "Invalid arguments: the input does not match the tool's schema",
            "Correct the input to the listed fields, then call again.",
        ),
        LinkRefusal::Caller { reason } => caller(*reason),
        LinkRefusal::RouterNotReady { state } => router_not_ready(*state),
        LinkRefusal::RequestIdUnavailable => Wording::new(
            "Request ID unavailable: the Router's clock could not stamp a new request ID; nothing was sent",
            "Pass your own requestId, or try again shortly.",
        ),
    }
}

fn invalid_request(reason: &InvalidRequestReason) -> Wording {
    let next = "Correct the request; resending it unchanged will be refused again.";
    let state = match reason {
        InvalidRequestReason::MalformedFrame => "the link could not encode the request".into(),
        InvalidRequestReason::RequestIdPolicy { field } => {
            format!("{field} does not match the operation's request-ID rule")
        }
        InvalidRequestReason::InvalidBatch => "the write batch is malformed".into(),
        InvalidRequestReason::InvalidReceiptBatch => "the receipt batch is malformed".into(),
        InvalidRequestReason::InvalidOffer => "the offer lacks the time it requires".into(),
        InvalidRequestReason::WrongDirection => {
            "the request is not allowed from a Mac to Central".into()
        }
        InvalidRequestReason::TooLargeToSend => "the request is too large to send".into(),
        InvalidRequestReason::UnknownTypedCall => "the link does not know this call".into(),
        InvalidRequestReason::UnmeasurableWrite => "the link could not measure the write".into(),
        InvalidRequestReason::UnstampedMessageRequired => {
            "a message must reach the outbox unstamped".into()
        }
        InvalidRequestReason::InvalidSendTime => "the write's send time is invalid".into(),
    };
    Wording::new(format!("Invalid request: {state}; nothing was sent"), next)
}

fn removed_input(field: RemovedField) -> Wording {
    let (state, next_step) = field.refusal_wording();
    Wording::new(state, next_step)
}

fn caller(reason: MessageCallerRefusal) -> Wording {
    match reason {
        MessageCallerRefusal::CallerRequired => Wording::new(
            "Caller required: no calling session was reported",
            "Set SWITCHBOARD_SESSION_ID (or one of CODEX_THREAD_ID, CLAUDE_CODE_SESSION_ID, CURSOR_CONVERSATION_ID, ANTIGRAVITY_CONVERSATION_ID), pass callerSessionId, and verify with `agent-collaboration whoami`.",
        ),
        MessageCallerRefusal::SessionClosed => Wording::new(
            "Calling session closed",
            "Use an open session for this operation.",
        ),
        MessageCallerRefusal::UnknownSession => Wording::new(
            "Unknown caller: this Mac has no session with that ID",
            UNKNOWN_SESSION_ADMIT_NEXT_STEP,
        ),
        MessageCallerRefusal::AmbiguousSession => Wording::new(
            "Ambiguous caller: more than one session on this Mac has that ID",
            "Set SWITCHBOARD_SESSION_ID to a session ID unique on this Mac and verify with `agent-collaboration whoami`.",
        ),
        MessageCallerRefusal::CouldNotTell => Wording::new(
            "Caller not admitted: the Router could not tell which session is calling",
            "Try again shortly.",
        ),
    }
}

fn router_not_ready(state: MessageFrontRefusal) -> Wording {
    let (state, next) = match state {
        MessageFrontRefusal::AwaitingFirstRead => (
            "the Router has not yet read this Mac's enrollment",
            "Try again shortly.",
        ),
        MessageFrontRefusal::NotEnrolled => (
            "this Mac is not enrolled",
            "Enroll this Mac, then try again.",
        ),
        MessageFrontRefusal::EnrollmentEnded => (
            "this Mac's enrollment has ended",
            "Enroll this Mac again, then try again.",
        ),
        MessageFrontRefusal::MetadataUnreadable => (
            "the Router cannot read this Mac's enrollment",
            "Try again shortly; if it persists, check the Router.",
        ),
        MessageFrontRefusal::Starting => ("the link is starting", "Try again shortly."),
        MessageFrontRefusal::Restarting => ("the link is restarting", "Try again shortly."),
        MessageFrontRefusal::EnrollmentMismatch => (
            "this Mac's enrollment does not match the running link",
            "Enroll this Mac again, then try again.",
        ),
        MessageFrontRefusal::ShuttingDown => (
            "the Router is shutting down",
            "Try again after the Router restarts.",
        ),
        MessageFrontRefusal::CouldNotStart => (
            "the link could not start",
            "Check the Router, then try again.",
        ),
    };
    Wording::new(format!("Router not ready: {state}; nothing was sent"), next)
}

#[cfg(test)]
#[path = "link_answers_test.rs"]
mod tests;
