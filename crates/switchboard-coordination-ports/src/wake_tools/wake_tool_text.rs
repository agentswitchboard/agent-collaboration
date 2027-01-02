#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Shared wake descriptions and receipts (R16). Only an authorized `WakeAnswer::Shown`
//! renders saved text. Preserve uncertainty so a caller never retries blind.
use super::{
    LostAnswer, MessageCallerRefusal, MessageFrontRefusal, WakeToolRefusal, WakeToolResult,
};
use crate::message_tools::{
    SESSION_NOT_ADMITTED_NEXT_STEP, SESSION_NOT_ADMITTED_STATE, UNKNOWN_SESSION_ADMIT_NEXT_STEP,
};
use workspace_model::automation_timing::FinishReason;
use workspace_model::s4a_wake_wire::{
    CancelDeliveryOutcome, DeliveryEvidence, FirstFireAnswer, WakeAnswer, WakeDeliveryState,
    WakeLifecycleCommand, WakeOperationKind, WakeOperationStatus,
};

macro_rules! wake_rules {
    () => {
        " Wake times sit on the UTC 5-minute grid: an off-grid time is refused, never rounded. \
         A one-shot wake is due within 7 days and ends at most 24 hours after it is due; a \
         repeating wake ends at most 7 days after it is made; longer-lived work uses \
         schedules. A creation receipt means the wake is arranged, never that the session \
         accepted anything. Wakes are not for prompt-cache keep-warm. Report your own harness \
         session ID as callerSessionId."
    };
}

pub const WAKE_SEND_DESCRIPTION: &str = concat!(
    "Arranges one wake that later delivers your text to an exact machineId and sessionId as \
     an ordinary message. Give operationId to retry safely; the same id is answered once. \
     onExisting decides what happens when the target already holds a wake.",
    wake_rules!()
);
pub const WAKE_LIST_DESCRIPTION: &str = concat!(
    "Lists the wakes you may see, without their saved text, 50 per page by default (at most \
     100); continue with the afterWakeId the page names.",
    wake_rules!()
);
pub const WAKE_SHOW_DESCRIPTION: &str = concat!(
    "Shows one wake: its saved text, timing, state, next due time, first fire and latest \
     delivery.",
    wake_rules!()
);
pub const WAKE_CANCEL_DESCRIPTION: &str = concat!(
    "Cancels one wake and says what became of its latest delivery: a hand-off in flight or \
     uncertain may still reach the session, and accepted input is never recalled. Its \
     creator, its target session or the owner may cancel it.",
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
    "Discards a retired or uncertain delivery so it is never handed off. Discarding an \
     uncertain delivery does not undo it: the session may already have the message.",
    wake_rules!()
);
pub const WAKE_RETRY_DELIVERY_DESCRIPTION: &str = concat!(
    "Schedules one retry of the latest retired delivery of a wake you created. Reuse operationId after a lost answer.",
    wake_rules!()
);
pub const WAKE_DISCARD_DELIVERY_DESCRIPTION: &str = concat!(
    "Discards a retired delivery of a wake you created. Refuses uncertain deliveries.",
    wake_rules!()
);
pub const WAKE_OPERATION_SHOW_DESCRIPTION: &str = concat!(
    "Shows what Central recorded for one operationId: applied (with the answer it recorded, \
     such as a created wake's id), in progress, uncertain, failed or not found. Use it after \
     an uncertain or lost answer before sending again.",
    wake_rules!()
);
pub const WAKE_WAIT_FIRST_FIRE_DESCRIPTION: &str = concat!(
    "Waits until a wake first fires, up to timeoutSeconds (1 to 1500, 60 by default). Fired \
     means the wake fired, not that the session accepted the message. A timed-out wait \
     returns a cursor to continue it.",
    wake_rules!()
);

/// Every wake tool's `/mcp/coordination` name and description, in CLI order.
pub const WAKE_TOOLS: [(&str, &str); 14] = [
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
    ("wake_retry_delivery", WAKE_RETRY_DELIVERY_DESCRIPTION),
    ("wake_discard_delivery", WAKE_DISCARD_DELIVERY_DESCRIPTION),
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
    "  wake retry-delivery|discard-delivery --delivery-id UUID [--operation-id UUID] [--json]\n",
    "  wake operation show --operation-id UUID [--json]\n",
    "  wake wait-first-fire --wake-id UUID [--timeout-seconds N] [--cursor CURSOR] [--json]\n",
    "  Times sit on the UTC 5-minute grid (off-grid refused, never rounded); a one-shot is due within 7 days and ends at most\n",
    "  24 hours after it is due; a repeating wake ends at most 7 days after it is made (use schedules for longer);\n",
    "  a creation receipt means arranged, never accepted; wakes are not for prompt-cache keep-warm.\n",
);

pub fn wake_answer_text(result: &WakeToolResult<WakeAnswer>) -> String {
    match result {
        WakeToolResult::Returned(answer) => answer_text(answer),
        WakeToolResult::Refused(refusal) => refusal.to_string(),
    }
}

fn answer_text(answer: &WakeAnswer) -> String {
    match answer {
        WakeAnswer::Created {
            wake_id,
            operation_id,
            next_due_at,
            expires_at,
            ..
        // A resend with the same operationId returns this same receipt, possibly after the
        // wake has fired, so it states only what the arrangement guarantees.
        } => format!(
            "Arranged wake {wake_id}: due {}, ends {}. A creation receipt confirms the \
             arrangement only, never delivery or acceptance; run wake_show or \
             wake_delivery_list for current delivery status.\nOperation id {}.",
            next_due_at.to_rfc3339(),
            expires_at.to_rfc3339(),
            operation_id.as_str()
        ),
        WakeAnswer::Listed {
            wakes,
            next_after_wake_id,
            ..
        } => {
            let rows = wakes
                .iter()
                .map(|wake| format!("{} · {}", wake.wake_id, due_text(wake.next_due_at.as_ref())));
            page_text(
                rows,
                "No wakes.",
                next_after_wake_id
                    .as_ref()
                    .map(|after| format!("More wakes: continue with afterWakeId {after}.")),
            )
        }
        WakeAnswer::Shown { wake, text } => format!(
            "Wake {} · {} · change {} (send as expectedChangeId){}\n{}",
            wake.wake_id,
            due_text(wake.next_due_at.as_ref()),
            wake.latest_change_id,
            wake.latest_delivery.as_ref()
                .filter(|delivery| delivery.state == WakeDeliveryState::NotDelivered)
                .map(|delivery| format!(" · {}", delivery_text(delivery.state, delivery.failure_reason)))
                .unwrap_or_default(),
            text.as_str()
        ),
        WakeAnswer::Cancelled {
            wake_id,
            delivery_outcome,
            ..
        } => format!(
            "Cancelled wake {wake_id}. {}",
            cancel_outcome_text(*delivery_outcome)
        ),
        WakeAnswer::Paused { wake_id, .. } => format!("Paused wake {wake_id}."),
        WakeAnswer::Resumed {
            wake_id,
            next_due_at,
            ..
        } => format!(
            "Resumed wake {wake_id} · {}.",
            due_text(next_due_at.as_ref())
        ),
        WakeAnswer::Finished {
            requested,
            wake_id,
            reason,
            latest_change_id,
            delivery_outcome,
            ..
        } => format!(
            "Wake {wake_id} was not {}: Central finished it instead ({}) · change \
             {latest_change_id}. Nothing more will fire. {}",
            match requested {
                WakeLifecycleCommand::Pause => "paused",
                WakeLifecycleCommand::Resume => "resumed",
                WakeLifecycleCommand::Cancel => "cancelled",
            },
            match reason {
                FinishReason::TimeLimit => "its end time had come",
                FinishReason::Completed => "no occurrence was left before its end",
            },
            cancel_outcome_text(*delivery_outcome)
        ),
        WakeAnswer::DeliveriesListed {
            deliveries,
            next_after_delivery_id,
            ..
        } => {
            let rows = deliveries.iter().map(|delivery| {
                format!(
                    "{} · {}",
                    delivery.delivery_id.as_str(),
                    delivery_text(delivery.state, delivery.failure_reason)
                )
            });
            page_text(
                rows,
                "No deliveries.",
                next_after_delivery_id.as_ref().map(|after| {
                    format!(
                        "More deliveries: continue with afterDeliveryId {}.",
                        after.as_str()
                    )
                }),
            )
        }
        WakeAnswer::DeliveryShown { delivery } => format!(
            "Delivery {} · {}.",
            delivery.delivery_id.as_str(),
            delivery_text(delivery.state, delivery.failure_reason)
        ),
        WakeAnswer::DeliveryReconciled(reconciled) => format!(
            "Delivery {}: {}; {}.",
            reconciled.delivery_id().as_str(),
            evidence_text(reconciled.evidence()),
            with_failure_reason(reconciled_state_text(reconciled.state()), reconciled.failure_reason())
        ),
        WakeAnswer::DeliveryRetryScheduled { operation_id, delivery_id } => format!(
            "Scheduled one retry for delivery {}. Use wake_delivery_show to check delivery. Operation id {}.",
            delivery_id.as_str(), operation_id.as_str()
        ),
        WakeAnswer::RetiredDeliveryDiscarded { operation_id, delivery_id } => format!(
            "Discarded retired delivery {}. Operation id {}.",
            delivery_id.as_str(), operation_id.as_str()
        ),
        WakeAnswer::DeliveryDiscarded {
            delivery_id,
            possibly_delivered,
            ..
        } => {
            if *possibly_delivered {
                format!(
                    "Discarded delivery {}: it will not be handed off again, but its last \
                     hand-off's result was lost and the session may already have the message. \
                     Check the session before sending it again.",
                    delivery_id.as_str()
                )
            } else {
                format!(
                    "Discarded delivery {}: it never reached the session and will not be \
                     handed off.",
                    delivery_id.as_str()
                )
            }
        }
        WakeAnswer::OperationShown {
            operation_id,
            status,
        } => {
            let operation = operation_id.as_str();
            match status {
                WakeOperationStatus::Applied { answer } => recorded_receipt_text(operation, answer),
                WakeOperationStatus::InProgress { .. } => format!(
                    "Operation {operation} is still being applied. Show it again before \
                     sending anything."
                ),
                WakeOperationStatus::Uncertain { kind } => format!(
                    "Central cannot tell whether operation {operation} was applied. {} Do not \
                     send it again until you know.",
                    uncertain_lookup_text(*kind)
                ),
                WakeOperationStatus::Failed { error } => error.to_string(),
                WakeOperationStatus::NotFound {} => {
                    format!("Central has no record of operation {operation}.")
                }
            }
        }
    }
}

/// An applied operation's recorded answer, worded as history: what Central answered when the
/// operation was applied, never the current state of the wake or its deliveries.
fn recorded_receipt_text(operation: &str, answer: &WakeAnswer) -> String {
    match answer {
        WakeAnswer::Created {
            wake_id,
            next_due_at,
            expires_at,
            ..
        } => format!(
            "Recorded receipt for operation {operation}: wake {wake_id} was arranged for {}, to \
             end {}. Run wake_show or wake_delivery_list for current delivery status.",
            next_due_at.to_rfc3339(),
            expires_at.to_rfc3339()
        ),
        WakeAnswer::Listed { .. }
        | WakeAnswer::Shown { .. }
        | WakeAnswer::Cancelled { .. }
        | WakeAnswer::Paused { .. }
        | WakeAnswer::Resumed { .. }
        | WakeAnswer::Finished { .. }
        | WakeAnswer::DeliveriesListed { .. }
        | WakeAnswer::DeliveryShown { .. }
        | WakeAnswer::DeliveryReconciled(_)
        | WakeAnswer::DeliveryDiscarded { .. }
        | WakeAnswer::DeliveryRetryScheduled { .. }
        | WakeAnswer::RetiredDeliveryDiscarded { .. }
        | WakeAnswer::OperationShown { .. } => format!(
            "Recorded receipt for operation {operation}, as Central answered when it was \
             applied:\n{}\nRun wake_show or wake_delivery_show for current status.",
            answer_text(answer)
        ),
    }
}

/// Where to look when Central cannot tell whether a write was applied. A lost send names no
/// wake the caller can show, so the caller lists wakes; other writes name what they changed.
fn uncertain_lookup_text(kind: WakeOperationKind) -> &'static str {
    match kind {
        WakeOperationKind::Send => {
            "Run wake_list to see whether the wake was arranged, or run wake_operation_show \
             again later."
        }
        WakeOperationKind::Cancel | WakeOperationKind::Pause | WakeOperationKind::Resume => {
            "Run wake_show for the wake it named, or run wake_operation_show again later."
        }
        WakeOperationKind::DeliveryReconcile
        | WakeOperationKind::DeliveryDiscard
        | WakeOperationKind::RetryDelivery
        | WakeOperationKind::DiscardDelivery => {
            "Run wake_delivery_show for the delivery it named, or run wake_operation_show again \
             later."
        }
        // Reads are never recorded; Central does not report one as uncertain.
        WakeOperationKind::List
        | WakeOperationKind::Show
        | WakeOperationKind::DeliveryList
        | WakeOperationKind::DeliveryShow
        | WakeOperationKind::OperationShow => "Run wake_operation_show again later.",
    }
}

/// A page's rows, or its empty line, then the continuation when Central named one.
fn page_text(
    rows: impl Iterator<Item = String>,
    empty: &str,
    continuation: Option<String>,
) -> String {
    let mut lines: Vec<String> = rows.collect();
    if lines.is_empty() {
        lines.push(empty.to_owned());
    }
    lines.extend(continuation);
    lines.join("\n")
}

/// What a cancel did to the latest delivery, said honestly: a hand-off in flight or uncertain
/// may still reach the session, and accepted input is never recalled.
fn cancel_outcome_text(outcome: CancelDeliveryOutcome) -> &'static str {
    match outcome {
        CancelDeliveryOutcome::NoDelivery => "It had not delivered anything.",
        CancelDeliveryOutcome::StillPending => {
            "It had already finished; its last delivery has not left Central yet and still will."
        }
        CancelDeliveryOutcome::Dropped => {
            "Its pending delivery was dropped before it left Central; the session will not get it."
        }
        CancelDeliveryOutcome::HandoffInFlight => {
            "Its delivery was already being handed off: the session may still accept it."
        }
        CancelDeliveryOutcome::PossiblyDelivered => {
            "Its delivery's hand-off result was lost: the session may already have the message."
        }
        CancelDeliveryOutcome::AlreadyAccepted => {
            "Its delivery was already accepted by the session; that is not recalled."
        }
        CancelDeliveryOutcome::NotDelivered => {
            "Its latest delivery had already ended without reaching the session."
        }
        CancelDeliveryOutcome::DiscardedPossiblyDelivered => {
            "Its last delivery was discarded after an uncertain hand-off; the session may \
             already have received it. Check the session before sending it again."
        }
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

fn delivery_text(
    state: WakeDeliveryState,
    reason: Option<workspace_model::s4a_wake_wire::WakeDeliveryFailureReason>,
) -> String {
    with_failure_reason(
        delivery_state_text(state),
        reason.filter(|_| state == WakeDeliveryState::NotDelivered),
    )
}

fn with_failure_reason(
    base: &str,
    reason: Option<workspace_model::s4a_wake_wire::WakeDeliveryFailureReason>,
) -> String {
    use workspace_model::s4a_wake_wire::WakeDeliveryFailureReason as Reason;
    if let Some(reason) = reason {
        let cause = match reason {
            Reason::SessionGone => "session gone",
            Reason::SessionClosed => "session closed",
            Reason::MachineRevoked => "machine revoked",
            Reason::GenerationMismatch => "generation mismatch",
            Reason::MachineNotConnected => "machine not connected",
            Reason::RetryableRefusal => "retryable refusal",
            Reason::Discarded => "discarded",
        };
        return format!("{base} ({cause})");
    }
    base.to_owned()
}
fn delivery_state_text(state: WakeDeliveryState) -> &'static str {
    match state {
        WakeDeliveryState::Undispatched => "not sent yet",
        WakeDeliveryState::Dispatching => "being handed off",
        WakeDeliveryState::Uncertain => "uncertain: it may have been delivered",
        WakeDeliveryState::Accepted => "accepted by the session",
        WakeDeliveryState::NotDelivered => "not delivered",
        WakeDeliveryState::DiscardedPossiblyDelivered => {
            "discarded, but the session may already have it: check before sending again"
        }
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
        WakeDeliveryState::DiscardedPossiblyDelivered => {
            "it is discarded, but the session may already have it"
        }
    }
}

fn evidence_text(evidence: &DeliveryEvidence) -> &'static str {
    match evidence {
        DeliveryEvidence::AcceptedBySession { .. } => "evidence shows the session accepted it",
        DeliveryEvidence::NotDelivered {} => "evidence shows it never reached the session",
        DeliveryEvidence::NoEvidence {} => "no evidence either way",
    }
}

#[cfg(test)]
#[path = "wake_tool_text_test.rs"]
mod tests;

impl std::error::Error for WakeToolRefusal {}

impl std::fmt::Display for WakeToolRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Self::AnswerLost(LostAnswer::Write { operation_id }) = self {
            return write!(
                formatter,
                "The answer was lost after the request left this Mac. Run wake_operation_show \
                 with operationId {} to learn what Central did before sending again; resending \
                 with that same operationId is answered once.",
                operation_id.as_str()
            );
        }
        let message = match self {
            Self::InvalidArguments => "Use the arguments listed for this wake tool.",
            Self::InvalidCaller => {
                "Provide a valid session id: set SWITCHBOARD_SESSION_ID and verify with `agent-collaboration whoami`."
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
            Self::OperationIdUnavailable => "This Mac could not create an operation id.",
            Self::WaitCapacityReached => {
                "This Router already holds 16 first-fire waits. Try again when one ends."
            }
            Self::UnexpectedReply => "Central returned a reply for a different wake request.",
            // A write's lost answer, which names its operation id, returned above.
            Self::AnswerLost(LostAnswer::Write { .. } | LostAnswer::Read {}) => {
                "The answer was lost after the request left this Mac. Nothing was recorded for this read; ask again."
            }
            Self::WaitLineDeadline => "The queue wait timed out. Nothing was sent. Try again.",
            Self::LinkChanged => {
                "The Central link changed. Nothing was sent. Retry on the current link."
            }
            Self::RunRetired => "This Router run has retired. Nothing was sent.",
            Self::CentralBusy => "Central is busy. Nothing was sent. Try again.",
            Self::TransportUnavailable => "The Router's wake tool reply is unavailable.",
            Self::Operation(error) => return write!(formatter, "{error}"),
        };
        formatter.write_str(message)
    }
}

#[cfg(test)]
#[path = "wake_delivery_text_test.rs"]
mod delivery_text_tests;
