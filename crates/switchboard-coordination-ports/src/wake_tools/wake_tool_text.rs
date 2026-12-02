#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The wake tools' wording (R16): every description states the grid, the seven-day limit,
//! that a receipt means arranged and never accepted, and that wakes are not prompt-cache
//! keep-warm. Refusals and errors name codes, fields, identities and states only: they never
//! echo a message's text or a secret. The one rendering that shows a wake's saved text is
//! `WakeAnswer::Shown`, returned only to a caller Central allowed to see that wake.
use super::{MessageCallerRefusal, MessageFrontRefusal, WakeToolRefusal, WakeToolResult};
use workspace_model::s4a_wake_wire::{
    DeliveryEvidence, FirstFireAnswer, WakeAnswer, WakeDeliveryState, WakeOperationStatus,
};

macro_rules! wake_rules {
    () => {
        " Wake times sit on the UTC 5-minute grid: an off-grid time is refused, never rounded. \
         A wake lasts at most 7 days; longer-lived work uses schedules. A creation receipt \
         means the wake is arranged, never that the session accepted anything. Wakes are not \
         for prompt-cache keep-warm. Report your own harness session ID as callerSessionId."
    };
}

pub const WAKE_SEND_DESCRIPTION: &str = concat!(
    "Arranges one wake that later delivers your text to an exact machineId and sessionId as \
     an ordinary message. Give operationId to retry safely; the same id is answered once. \
     onExisting decides what happens when the target already holds a wake.",
    wake_rules!()
);
pub const WAKE_LIST_DESCRIPTION: &str = concat!(
    "Lists the wakes you may see, 50 per page by default (at most 100); continue with \
     afterWakeId.",
    wake_rules!()
);
pub const WAKE_SHOW_DESCRIPTION: &str = concat!(
    "Shows one wake: its timing, state, next due time, first fire and latest delivery.",
    wake_rules!()
);
pub const WAKE_CANCEL_DESCRIPTION: &str = concat!(
    "Cancels one wake. Its creator, its target session or the owner may cancel it.",
    wake_rules!()
);
pub const WAKE_PAUSE_DESCRIPTION: &str = concat!(
    "Pauses one wake; its next due time is frozen until it resumes. Its creator, its target \
     session or the owner may pause it.",
    wake_rules!()
);
pub const WAKE_RESUME_DESCRIPTION: &str = concat!(
    "Resumes one paused wake from its next due time on the grid.",
    wake_rules!()
);
pub const WAKE_DELIVERY_LIST_DESCRIPTION: &str = concat!(
    "Lists one wake's deliveries and the state Central last learned for each.",
    wake_rules!()
);
pub const WAKE_DELIVERY_SHOW_DESCRIPTION: &str = concat!(
    "Shows one delivery: the occurrence it covers and its state.",
    wake_rules!()
);
pub const WAKE_DELIVERY_RECONCILE_DESCRIPTION: &str = concat!(
    "Asks Central to settle an uncertain delivery from the evidence it can read. It never \
     marks a delivery delivered on your word.",
    wake_rules!()
);
pub const WAKE_DELIVERY_DISCARD_DESCRIPTION: &str = concat!(
    "Discards a retired delivery so it is never handed off.",
    wake_rules!()
);
pub const WAKE_OPERATION_SHOW_DESCRIPTION: &str = concat!(
    "Shows what Central recorded for one operationId: applied, failed or not found. Use it \
     after an uncertain or lost answer before sending again.",
    wake_rules!()
);
pub const WAKE_WAIT_FIRST_FIRE_DESCRIPTION: &str = concat!(
    "Waits until a wake first fires, up to timeoutSeconds (1 to 1500, 60 by default). Fired \
     means the wake fired, not that the session accepted the message. A timed-out wait \
     returns a cursor to continue it.",
    wake_rules!()
);

/// Every wake tool's `/mcp/coordination` name and description, in CLI order.
pub const WAKE_TOOLS: [(&str, &str); 12] = [
    ("wake_send", WAKE_SEND_DESCRIPTION),
    ("wake_list", WAKE_LIST_DESCRIPTION),
    ("wake_show", WAKE_SHOW_DESCRIPTION),
    ("wake_cancel", WAKE_CANCEL_DESCRIPTION),
    ("wake_pause", WAKE_PAUSE_DESCRIPTION),
    ("wake_resume", WAKE_RESUME_DESCRIPTION),
    ("wake_delivery_list", WAKE_DELIVERY_LIST_DESCRIPTION),
    ("wake_delivery_show", WAKE_DELIVERY_SHOW_DESCRIPTION),
    (
        "wake_delivery_reconcile",
        WAKE_DELIVERY_RECONCILE_DESCRIPTION,
    ),
    ("wake_delivery_discard", WAKE_DELIVERY_DISCARD_DESCRIPTION),
    ("wake_operation_show", WAKE_OPERATION_SHOW_DESCRIPTION),
    ("wake_wait_first_fire", WAKE_WAIT_FIRST_FIRE_DESCRIPTION),
];

pub const WAKE_CLI_HELP: &str = concat!(
    "  wake send --target PAIR_JSON --timing JSON --expiry JSON --text TEXT --delivery-mode MODE --on-existing refuse|replace [--operation-id UUID] [--generation-guard UUID] [--json]\n",
    "  wake list [--state STATE] [--target PAIR_JSON] [--limit N] [--after-wake-id UUID] [--json]\n",
    "  wake show --wake-id UUID [--json]\n",
    "  wake cancel|pause|resume --wake-id UUID [--operation-id UUID] [--expected-change-id UUID] [--json]\n",
    "  wake delivery list --wake-id UUID [--limit N] [--after-delivery-id UUID] [--json]\n",
    "  wake delivery show --delivery-id UUID [--json]\n",
    "  wake delivery reconcile|discard --delivery-id UUID [--operation-id UUID] [--json]\n",
    "  wake operation show --operation-id UUID [--json]\n",
    "  wake wait-first-fire --wake-id UUID [--timeout-seconds N] [--cursor CURSOR] [--json]\n",
    "  Times sit on the UTC 5-minute grid (off-grid refused, never rounded); a wake lasts at most 7 days (use schedules for longer);\n",
    "  a creation receipt means arranged, never accepted; wakes are not for prompt-cache keep-warm.\n",
);

pub fn wake_answer_text(result: &WakeToolResult<WakeAnswer>) -> String {
    let answer = match result {
        WakeToolResult::Returned(answer) => answer,
        WakeToolResult::Refused(refusal) => return refusal.to_string(),
    };
    match answer {
        WakeAnswer::Created {
            wake_id,
            operation_id,
            next_due_at,
            expires_at,
            ..
        } => format!(
            "Arranged wake {wake_id}: first due {}, ends {}. Nothing is delivered yet; each \
             delivery reports its own state.\nOperation id {}.",
            next_due_at.to_rfc3339(),
            expires_at.to_rfc3339(),
            operation_id.as_str()
        ),
        WakeAnswer::Listed { wakes, .. } if wakes.is_empty() => "No wakes.".to_owned(),
        WakeAnswer::Listed { wakes, .. } => wakes
            .iter()
            .map(|wake| format!("{} · {}", wake.wake_id, due_text(wake.next_due_at.as_ref())))
            .collect::<Vec<_>>()
            .join("\n"),
        WakeAnswer::Shown { wake } => format!(
            "Wake {} · {}\n{}",
            wake.wake_id,
            due_text(wake.next_due_at.as_ref()),
            wake.text.as_str()
        ),
        WakeAnswer::Cancelled { wake_id, .. } => format!("Cancelled wake {wake_id}."),
        WakeAnswer::Paused { wake_id, .. } => format!("Paused wake {wake_id}."),
        WakeAnswer::Resumed {
            wake_id,
            next_due_at,
            ..
        } => format!(
            "Resumed wake {wake_id} · {}.",
            due_text(next_due_at.as_ref())
        ),
        WakeAnswer::DeliveriesListed { deliveries, .. } if deliveries.is_empty() => {
            "No deliveries.".to_owned()
        }
        WakeAnswer::DeliveriesListed { deliveries, .. } => deliveries
            .iter()
            .map(|delivery| {
                format!(
                    "{} · {}",
                    delivery.delivery_id.as_str(),
                    delivery_state_text(delivery.state)
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
        WakeAnswer::DeliveryShown { delivery } => format!(
            "Delivery {} · {}.",
            delivery.delivery_id.as_str(),
            delivery_state_text(delivery.state)
        ),
        WakeAnswer::DeliveryReconciled(reconciled) => format!(
            "Delivery {}: {}; {}.",
            reconciled.delivery_id().as_str(),
            evidence_text(reconciled.evidence()),
            reconciled_state_text(reconciled.state())
        ),
        WakeAnswer::DeliveryDiscarded { delivery_id, .. } => {
            format!("Discarded delivery {}.", delivery_id.as_str())
        }
        WakeAnswer::OperationShown {
            operation_id,
            status,
        } => match status {
            WakeOperationStatus::Applied { .. } => {
                format!("Operation {} was applied.", operation_id.as_str())
            }
            WakeOperationStatus::Failed { error } => error.to_string(),
            WakeOperationStatus::NotFound {} => {
                format!(
                    "Central has no record of operation {}.",
                    operation_id.as_str()
                )
            }
        },
    }
}

pub fn first_fire_text(result: &WakeToolResult<FirstFireAnswer>) -> String {
    match result {
        WakeToolResult::Returned(FirstFireAnswer::Fired { fired_at, .. }) => format!(
            "Fired at {}. Firing is not delivery; show the delivery for its state.",
            fired_at.to_rfc3339()
        ),
        WakeToolResult::Returned(FirstFireAnswer::Paused {}) => "The wake is paused.".to_owned(),
        WakeToolResult::Returned(FirstFireAnswer::Cancelled {}) => {
            "The wake was cancelled before it fired.".to_owned()
        }
        WakeToolResult::Returned(FirstFireAnswer::FinishedWithoutFiring { .. }) => {
            "The wake finished without firing.".to_owned()
        }
        WakeToolResult::Returned(FirstFireAnswer::TimedOut { cursor }) => {
            format!("Not fired yet. Continue with cursor {}.", cursor.as_str())
        }
        WakeToolResult::Refused(refusal) => refusal.to_string(),
    }
}

fn due_text(next_due_at: Option<&workspace_model::Timestamp>) -> String {
    next_due_at.map_or_else(
        || "no next due time".to_owned(),
        |due| format!("next due {}", due.to_rfc3339()),
    )
}

fn delivery_state_text(state: WakeDeliveryState) -> &'static str {
    match state {
        WakeDeliveryState::Undispatched => "not sent yet",
        WakeDeliveryState::Dispatching => "being handed off",
        WakeDeliveryState::Uncertain => "uncertain: it may have been delivered",
        WakeDeliveryState::Accepted => "accepted by the session",
        WakeDeliveryState::NotDelivered => "not delivered",
    }
}

/// Where a reconcile left the delivery, as Central reported it. A queued retry is never
/// worded as an ending, so the caller is not led to send the message again by hand.
fn reconciled_state_text(state: WakeDeliveryState) -> &'static str {
    match state {
        WakeDeliveryState::Undispatched => {
            "it has not reached the session yet and is queued for its one retry at the next five-minute mark; do not send it again"
        }
        WakeDeliveryState::NotDelivered => "it ended without reaching the session",
        WakeDeliveryState::Accepted => "it is now accepted by the session",
        WakeDeliveryState::Uncertain => "it is still uncertain: it may have been delivered",
        WakeDeliveryState::Dispatching => "it is being handed off",
    }
}

fn evidence_text(evidence: &DeliveryEvidence) -> &'static str {
    match evidence {
        DeliveryEvidence::AcceptedBySession { .. } => "evidence shows the session accepted it",
        DeliveryEvidence::NotDelivered {} => "evidence shows it never reached the session",
        DeliveryEvidence::NoEvidence {} => "no evidence either way",
    }
}

impl std::error::Error for WakeToolRefusal {}

impl std::fmt::Display for WakeToolRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::InvalidArguments => "Use the arguments listed for this wake tool.",
            Self::InvalidCaller => {
                "Provide a valid session id: set SWITCHBOARD_SESSION_ID and verify with `agent-collaboration whoami`."
            }
            Self::Caller(reason) => match reason {
                MessageCallerRefusal::CallerRequired => {
                    "Report your current session id: set SWITCHBOARD_SESSION_ID and verify with `agent-collaboration whoami`."
                }
                MessageCallerRefusal::UnknownSession => {
                    "No session on this Mac matches the reported id."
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
            Self::OperationIdUnavailable => "This Mac could not create an operation id.",
            Self::WaitCapacityReached => {
                "This Router already holds 16 first-fire waits. Try again when one ends."
            }
            Self::UnexpectedReply => "Central returned a reply for a different wake request.",
            Self::AnswerLost => {
                "The answer was lost. Show the operation by its operation id before sending again."
            }
            Self::TransportUnavailable => "The Router's wake tool reply is unavailable.",
            Self::Operation(error) => return write!(formatter, "{error}"),
        };
        formatter.write_str(message)
    }
}
