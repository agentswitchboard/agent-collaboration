#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The approval tools' wording. Every description says the call needs the session's own Hop 1
//! bearer, that Central alone decides, that a lasting or unverified option is a person's to
//! choose, and that a lost write is repeated with the same operationId. Refusals name stages,
//! codes and ids only: never a bearer token, a session secret or offer text. Only a read shows
//! the offer, to a session Central allowed to see it.
use super::{
    ApprovalLostAnswer, ApprovalToolRefusal, ApprovalToolResult, DecideApprovalAsSessionReply,
    ListApprovalsForSessionReply, MessageCallerRefusal, MessageFrontRefusal, PassOnApprovalReply,
    ReadApprovalForSessionReply, RequestSummary,
};
use crate::message_tools::{
    SESSION_NOT_ADMITTED_NEXT_STEP, SESSION_NOT_ADMITTED_STATE, UNKNOWN_SESSION_ADMIT_NEXT_STEP,
};
use approval_request_protocol::{ApprovalDestination, ApprovalSummaryState};
use serde::Serialize;

macro_rules! approval_rules {
    () => {
        " Call it from the session the approval was routed to, with that session's own MCP \
         bearer token; a call without one is refused before anything is looked up. Central \
         alone decides: the first valid answer wins. Errors and refusals name stages, codes and \
         ids only; they never echo a token, a session secret or offer text."
    };
}

pub const APPROVAL_LIST_DESCRIPTION: &str = concat!(
    "Lists the approval requests routed to your session, without their offers (approval_read \
     returns one). next is always present: continue with cursor set to next until next is \
     null.",
    approval_rules!()
);
pub const APPROVAL_READ_DESCRIPTION: &str = concat!(
    "Shows one approval request routed to your session: its offer, its state and its deadline. \
     A request you may not see answers notVisible, the same as one that does not exist.",
    approval_rules!()
);
pub const APPROVAL_DECIDE_DESCRIPTION: &str = concat!(
    "Answers one approval request routed to your session with one offered option \
     ({\"kind\":\"approval\",\"optionId\":N}) or a question's answer \
     ({\"kind\":\"question\",\"answer\":...}). An option kept until changed or of unverified \
     duration answers personRequired: pass the request on with approval_pass_on instead. Give \
     operationId to retry safely; the same id with the same answer is answered once, from what \
     Central recorded, for 24 hours.",
    approval_rules!()
);
pub const APPROVAL_PASS_ON_DESCRIPTION: &str = concat!(
    "Passes one approval request routed to your session up to your own parent session, or to \
     the organization's people when you have none. The 1-hour deadline does not reset, and you \
     keep your right to read and answer it. Give operationId to retry safely; the same id is \
     answered once, from what Central recorded, for 24 hours.",
    approval_rules!()
);

/// Every approval tool's `/mcp/coordination` name and description, in CLI order.
pub const APPROVAL_TOOLS: [(&str, &str); 4] = [
    ("approval_list", APPROVAL_LIST_DESCRIPTION),
    ("approval_read", APPROVAL_READ_DESCRIPTION),
    ("approval_decide", APPROVAL_DECIDE_DESCRIPTION),
    ("approval_pass_on", APPROVAL_PASS_ON_DESCRIPTION),
];

pub const APPROVAL_CLI_HELP: &str = concat!(
    "  approval list [--cursor UUID] [--json]\n",
    "  approval read <request_id> [--json]\n",
    "  approval decide <request_id> (--option N | --question-json JSON | --decline-question) [--operation-id UUID] [--json]\n",
    "  approval pass-on <request_id> [--operation-id UUID] [--json]\n",
    "  Runs as the calling session with its MCP bearer token (SWITCHBOARD_MCP_BEARER_TOKEN, or the token\n",
    "  `codex-router session admit` wrote); a lost decide or pass-on names the operation id to send again.\n",
);

pub fn approval_list_text(result: &ApprovalToolResult<ListApprovalsForSessionReply>) -> String {
    let reply = match result {
        ApprovalToolResult::Returned(reply) => reply,
        ApprovalToolResult::Refused(refusal) => return refusal.to_string(),
    };
    let ListApprovalsForSessionReply::Page { items, next } = reply;
    let mut lines: Vec<String> = items.iter().map(summary_line).collect();
    if lines.is_empty() {
        lines.push("No approval requests on this page.".to_owned());
    }
    lines.push(match next {
        Some(cursor) => format!("More: call approval_list again with cursor {cursor}."),
        None => "End of list.".to_owned(),
    });
    lines.join("\n")
}

pub fn approval_read_text(result: &ApprovalToolResult<ReadApprovalForSessionReply>) -> String {
    match result {
        ApprovalToolResult::Refused(refusal) => refusal.to_string(),
        ApprovalToolResult::Returned(ReadApprovalForSessionReply::NotVisible {}) => {
            NOT_VISIBLE.to_owned()
        }
        ApprovalToolResult::Returned(ReadApprovalForSessionReply::Request { view }) => format!(
            "Approval request {}:\n{}",
            view.request_id(),
            pretty_wire_text(view.as_ref())
        ),
    }
}

pub fn approval_decide_text(result: &ApprovalToolResult<DecideApprovalAsSessionReply>) -> String {
    let reply = match result {
        ApprovalToolResult::Returned(reply) => reply,
        ApprovalToolResult::Refused(refusal) => return refusal.to_string(),
    };
    match reply {
        DecideApprovalAsSessionReply::SavedDecision { decision } => {
            format!("Decision saved: {}.", wire_text(decision))
        }
        DecideApprovalAsSessionReply::AlreadyDecided { by, at } => format!(
            "Already decided by {} at {}. Your answer was not recorded.",
            wire_text(by),
            wire_text(at)
        ),
        DecideApprovalAsSessionReply::TooLate {} => TOO_LATE.to_owned(),
        DecideApprovalAsSessionReply::PersonRequired {} => {
            "Only a person may choose that option: it lasts until changed or its duration is \
             not verified. The request is still waiting; pass it on with approval_pass_on."
                .to_owned()
        }
        DecideApprovalAsSessionReply::Invalid { reason } => format!(
            "The answer does not fit the offer: {}. Read the request and answer again with a \
             new operationId.",
            wire_text(reason)
        ),
        DecideApprovalAsSessionReply::NotVisible {} => NOT_VISIBLE.to_owned(),
        DecideApprovalAsSessionReply::OperationConflict {} => OPERATION_CONFLICT.to_owned(),
    }
}

pub fn approval_pass_on_text(result: &ApprovalToolResult<PassOnApprovalReply>) -> String {
    let reply = match result {
        ApprovalToolResult::Returned(reply) => reply,
        ApprovalToolResult::Refused(refusal) => return refusal.to_string(),
    };
    match reply {
        PassOnApprovalReply::PassedOn { to } => match to {
            ApprovalDestination::Session { session_id } => {
                format!("Passed on to parent session {session_id}.")
            }
            ApprovalDestination::People {} => "Passed on to the organization's people.".to_owned(),
        },
        PassOnApprovalReply::PassedOnAndDecided { by, at, .. } => format!(
            "Passed on to people and automatically approved by {} at {}.",
            wire_text(by),
            wire_text(at)
        ),
        PassOnApprovalReply::AlreadyDecided { by, at } => format!(
            "Already decided by {} at {}. Nothing was passed on.",
            wire_text(by),
            wire_text(at)
        ),
        PassOnApprovalReply::TooLate {} => TOO_LATE.to_owned(),
        PassOnApprovalReply::NotVisible {} => NOT_VISIBLE.to_owned(),
        PassOnApprovalReply::OperationConflict {} => OPERATION_CONFLICT.to_owned(),
    }
}

const NOT_VISIBLE: &str = "No approval request with that id is visible to this session.";
const TOO_LATE: &str = "The request has already ended: it timed out or was cancelled.";
const OPERATION_CONFLICT: &str = "That operationId was already used for a different request or \
     answer. Send this call with a new operationId.";

/// One request's list line; a list never carries the offer.
fn summary_line(summary: &RequestSummary) -> String {
    let state = match &summary.state {
        ApprovalSummaryState::Waiting {} => "waiting".to_owned(),
        ApprovalSummaryState::Ended { ending } => format!("ended {}", wire_text(ending)),
    };
    format!(
        "{} · {} · {state} · raised {} · deadline {}",
        summary.request_id,
        wire_text(&summary.kind),
        wire_text(&summary.raised_at),
        wire_text(&summary.deadline),
    )
}

fn wire_text(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "unreadable".to_owned())
}

fn pretty_wire_text(value: &impl Serialize) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "unreadable".to_owned())
}

impl std::error::Error for ApprovalToolRefusal {}

impl std::fmt::Display for ApprovalToolRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Self::AnswerLost(ApprovalLostAnswer::Write { operation_id }) = self {
            return write!(
                formatter,
                "The answer was lost after the request left this Mac. Send the same request again \
                 with operationId {operation_id}: Central answers a repeated operationId with the \
                 same intent once, with what it recorded, so it never decides or passes on twice. \
                 Do not send it without that operationId."
            );
        }
        let message = match self {
            Self::InvalidArguments => "Use the arguments listed for this approval tool.",
            Self::InvalidCaller => {
                "Provide a valid session id: set SWITCHBOARD_SESSION_ID and verify with `agent-collaboration whoami`."
            }
            Self::AuthenticationRequired => {
                "Approval tools need the calling session's own MCP bearer token. A managed session \
                 receives it from the Router; a shell sets SWITCHBOARD_MCP_BEARER_TOKEN."
            }
            Self::Caller(reason) => match reason {
                MessageCallerRefusal::CallerRequired => {
                    "Report your current session id: set SWITCHBOARD_SESSION_ID and verify with `agent-collaboration whoami`."
                }
                MessageCallerRefusal::SessionClosed => {
                    "Calling session closed. Use an open session for this operation."
                }
                MessageCallerRefusal::UnknownSession => {
                    return write!(
                        formatter,
                        "No session on this Mac matches the reported id. {UNKNOWN_SESSION_ADMIT_NEXT_STEP}"
                    );
                }
                MessageCallerRefusal::AmbiguousSession => {
                    "Two sessions on this Mac match the reported id. Set SWITCHBOARD_SESSION_ID to a unique session id."
                }
                MessageCallerRefusal::CouldNotTell => {
                    "This Mac could not verify that the reported session exists."
                }
            },
            Self::Front(reason) => match reason {
                MessageFrontRefusal::AwaitingFirstRead => "Waiting for the first enrollment check.",
                MessageFrontRefusal::NotEnrolled => "This Mac is not enrolled.",
                MessageFrontRefusal::EnrollmentEnded => "This Mac's enrollment ended.",
                MessageFrontRefusal::MetadataUnreadable => {
                    "This Mac's enrollment status could not be read."
                }
                MessageFrontRefusal::Starting => "The Router's link to Central is starting.",
                MessageFrontRefusal::Restarting => {
                    "The Router's link to Central is restarting. Try again when it is ready."
                }
                MessageFrontRefusal::EnrollmentMismatch => {
                    "This Mac is enrolled in another organization or sign-in deployment."
                }
                MessageFrontRefusal::ShuttingDown => "The Router is shutting down.",
                MessageFrontRefusal::CouldNotStart => {
                    "The Router's link to Central could not start."
                }
            },
            Self::NoCentralLink => "This Router has no link to Central.",
            Self::SessionNotAdmitted => {
                return write!(
                    formatter,
                    "{SESSION_NOT_ADMITTED_STATE}. {SESSION_NOT_ADMITTED_NEXT_STEP}"
                );
            }
            Self::SessionProofNotAccepted => {
                "Central did not accept this session's proof. Nothing was read or recorded."
            }
            Self::OperationIdUnavailable => "This Mac could not create an operation id.",
            Self::UnexpectedReply => "Central returned a reply for a different approval request.",
            // A write's lost answer, which names its operation id, returned above.
            Self::AnswerLost(ApprovalLostAnswer::Write { .. } | ApprovalLostAnswer::Read {}) => {
                "The answer was lost after the request left this Mac. Nothing was recorded for this read; ask again."
            }
            Self::WaitLineDeadline => "The queue wait timed out. Nothing was sent. Try again.",
            Self::LinkChanged => {
                "The Central link changed. Nothing was sent. Retry on the current link."
            }
            Self::RunRetired => "This Router run has retired. Nothing was sent.",
            Self::CentralBusy => "Central is busy. Nothing was sent. Try again.",
            Self::TransportUnavailable => "The Router's approval tool reply is unavailable.",
        };
        formatter.write_str(message)
    }
}

#[cfg(test)]
#[path = "approval_tool_text_test.rs"]
mod tests;
