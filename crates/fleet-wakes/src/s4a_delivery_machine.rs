#![deny(clippy::wildcard_enum_match_arm)]
//! The S4a delivery machine (R5, R9, R10, R15; owner D5 and D6): one wake message from
//! `Pending` to its outcome, with one retry at the next five-minute mark, stale-attempt
//! fencing, discard after pause or cancel, and honest uncertainty.
use crate::s4a_handoff::{
    HandoffOutcome, HandoffReceipt, HandoffRequest, PermanentFailure, TemporaryFailure,
};
use crate::s4a_wake_model::{DeliveryView, WakeCaller, WakeCreator, WakeRefusal};
use crate::s4a_wake_rules::GRID_SECONDS;
use central_engine_model::{
    Context, EngineTime, EventTag, Machine, MachineKind, StateTag, Transition, TransitionError,
    aligned_strictly_after,
};
use workspace_model::automation_timing::DeliveryId;

pub struct WakeDeliveryMachine;

/// Permission to re-arm one retired delivery, held only after its wake allowed it.
///
/// Its fields are crate-private, so nothing outside `fleet-wakes` can forge one; inside the
/// crate only `s4a_delivery_rearm::rearm_retired_delivery` issues it, after checking the wake.
/// It lives here so the re-arm module depends on this machine and never the reverse.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RearmApproval {
    pub(crate) delivery_id: DeliveryId,
    pub(crate) by: WakeCaller,
}

/// One wake delivery: what it carries, whose wake made it, and where it is.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WakeDelivery {
    pub delivery_id: DeliveryId,
    pub creator: WakeCreator,
    pub handoff: HandoffRequest,
    pub state: DeliveryState,
}

impl WakeDelivery {
    /// A delivery the wake machine just created.
    #[must_use]
    pub fn pending(delivery_id: DeliveryId, creator: WakeCreator, handoff: HandoffRequest) -> Self {
        Self {
            delivery_id,
            creator,
            handoff,
            state: DeliveryState::Pending { next_attempt: 1 },
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeliveryState {
    /// Waiting to be handed off as attempt `next_attempt`.
    Pending {
        next_attempt: u32,
    },
    Dispatching {
        attempt: u32,
        /// Set once the wake is paused or cancelled: a known failure then discards it.
        discard_on_failure: bool,
    },
    /// The one retry, at the next five-minute mark.
    Retryable {
        attempt: u32,
        next_retry_at: EngineTime,
    },
    Accepted {
        receipt: HandoffReceipt,
    },
    Failed {
        reason: PermanentFailure,
    },
    /// A temporary failure on the retry. Only the owner or creator can re-arm it.
    Retired {
        attempt: u32,
        reason: TemporaryFailure,
    },
    /// The result was lost. Never retried automatically and never marked delivered by hand.
    Uncertain {
        attempt: u32,
        discard_on_failure: bool,
    },
    Discarded {
        possibly_delivered: bool,
    },
}

impl DeliveryState {
    /// What the wake machine learns about this delivery. A discard after a lost hand-off keeps
    /// saying the session may have the message, so a later cancel never calls it undelivered.
    #[must_use]
    pub fn wake_view(&self) -> DeliveryView {
        use workspace_model::s4a_wake_wire::WakeDeliveryFailureReason as Reason;
        match self {
            Self::Pending { .. } | Self::Retryable { .. } => DeliveryView::Undispatched,
            Self::Dispatching { .. } => DeliveryView::Dispatching,
            Self::Uncertain { .. } => DeliveryView::Uncertain,
            Self::Accepted { .. } => DeliveryView::Accepted,
            Self::Discarded {
                possibly_delivered: true,
            } => DeliveryView::DiscardedPossiblyDelivered,
            Self::Failed { reason } => DeliveryView::NotDelivered {
                reason: Some(match reason {
                    PermanentFailure::SessionGone => Reason::SessionGone,
                    PermanentFailure::SessionClosed => Reason::SessionClosed,
                    PermanentFailure::MachineRevoked => Reason::MachineRevoked,
                    PermanentFailure::GenerationMismatch => Reason::GenerationMismatch,
                }),
            },
            Self::Retired { reason, .. } => DeliveryView::NotDelivered {
                reason: Some(match reason {
                    TemporaryFailure::MachineNotConnected => Reason::MachineNotConnected,
                    TemporaryFailure::RetryableRefusal => Reason::RetryableRefusal,
                }),
            },
            Self::Discarded {
                possibly_delivered: false,
            } => DeliveryView::NotDelivered {
                reason: Some(Reason::Discarded),
            },
        }
    }
}

impl StateTag for WakeDelivery {
    fn state_tag(&self) -> &'static str {
        match self.state {
            DeliveryState::Pending { .. } => "pending",
            DeliveryState::Dispatching { .. } => "dispatching",
            DeliveryState::Retryable { .. } => "retryable",
            DeliveryState::Accepted { .. } => "accepted",
            DeliveryState::Failed { .. } => "failed",
            DeliveryState::Retired { .. } => "retired",
            DeliveryState::Uncertain { .. } => "uncertain",
            DeliveryState::Discarded { .. } => "discarded",
        }
    }
    fn is_terminal(&self) -> bool {
        match self.state {
            DeliveryState::Accepted { .. }
            | DeliveryState::Failed { .. }
            | DeliveryState::Discarded { .. } => true,
            DeliveryState::Pending { .. }
            | DeliveryState::Dispatching { .. }
            | DeliveryState::Retryable { .. }
            | DeliveryState::Retired { .. }
            | DeliveryState::Uncertain { .. } => false,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeliveryEvent {
    /// The driver claimed the pending delivery and is handing it off as `attempt`.
    Dispatched {
        attempt: u32,
    },
    Outcome {
        attempt: u32,
        outcome: HandoffOutcome,
    },
    WakePausedOrCancelled,
    RetryDue,
    /// A later lookup settled what happened to the uncertain hand-off of `attempt`; evidence
    /// about any other attempt changes nothing.
    Reconciled {
        attempt: u32,
        outcome: HandoffOutcome,
    },
    /// The owner or the wake's creator gives up on an uncertain delivery.
    DiscardedBy(WakeCaller),
    /// The owner or creator re-arms a retired delivery. Only the decision against the wake
    /// (`rearm_retired_delivery`) issues the approval, so the wake keeps one open delivery.
    AdminRetry(RearmApproval),
    AdminDiscard(WakeCaller),
}

impl EventTag for DeliveryEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Dispatched { .. } => "dispatched",
            Self::Outcome { .. } => "outcome",
            Self::WakePausedOrCancelled => "wake_paused_or_cancelled",
            Self::RetryDue => "retry_due",
            Self::Reconciled { .. } => "reconciled",
            Self::DiscardedBy(_) => "discarded_by",
            Self::AdminRetry(_) => "admin_retry",
            Self::AdminDiscard(_) => "admin_discard",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeliveryEffect {
    /// Hand the message to message delivery as this attempt.
    SubmitHandoff {
        attempt: u32,
        request: HandoffRequest,
    },
}

type Step = Result<(WakeDelivery, Vec<DeliveryEffect>), TransitionError<WakeRefusal>>;

impl Machine for WakeDeliveryMachine {
    const KIND: MachineKind = MachineKind("s4a_wake_delivery");
    type State = WakeDelivery;
    type Event = DeliveryEvent;
    type Effect = DeliveryEffect;
    type Error = WakeRefusal;

    fn transition(
        delivery: &WakeDelivery,
        event: DeliveryEvent,
        context: &mut Context<'_>,
    ) -> Step {
        let now = context.now;
        let not_allowed = || TransitionError::NotAllowed {
            state: delivery.state_tag(),
            event: event.event_tag(),
        };
        let moved = |state: DeliveryState| -> Step { Ok((with_state(delivery, state), vec![])) };
        match (&delivery.state, &event) {
            (DeliveryState::Pending { next_attempt }, DeliveryEvent::Dispatched { attempt }) => {
                if attempt != next_attempt {
                    return Err(TransitionError::Domain(WakeRefusal::StaleAttempt));
                }
                let next = with_state(
                    delivery,
                    DeliveryState::Dispatching {
                        attempt: *attempt,
                        discard_on_failure: false,
                    },
                );
                Ok((
                    next,
                    vec![DeliveryEffect::SubmitHandoff {
                        attempt: *attempt,
                        request: delivery.handoff.clone(),
                    }],
                ))
            }
            (
                DeliveryState::Dispatching {
                    attempt: current,
                    discard_on_failure,
                },
                DeliveryEvent::Outcome { attempt, outcome },
            ) if current == attempt => moved(settle(outcome, *attempt, *discard_on_failure, now)),
            // Fencing: an outcome for any attempt but the one in flight changes nothing.
            (
                DeliveryState::Pending { .. }
                | DeliveryState::Dispatching { .. }
                | DeliveryState::Retryable { .. }
                | DeliveryState::Accepted { .. }
                | DeliveryState::Failed { .. }
                | DeliveryState::Retired { .. }
                | DeliveryState::Uncertain { .. }
                | DeliveryState::Discarded { .. },
                DeliveryEvent::Outcome { .. },
            ) => Err(TransitionError::Domain(WakeRefusal::StaleAttempt)),
            (
                DeliveryState::Pending { .. } | DeliveryState::Retryable { .. },
                DeliveryEvent::WakePausedOrCancelled,
            ) => moved(DeliveryState::Discarded {
                possibly_delivered: false,
            }),
            (DeliveryState::Dispatching { attempt, .. }, DeliveryEvent::WakePausedOrCancelled) => {
                moved(DeliveryState::Dispatching {
                    attempt: *attempt,
                    discard_on_failure: true,
                })
            }
            (DeliveryState::Uncertain { attempt, .. }, DeliveryEvent::WakePausedOrCancelled) => {
                moved(DeliveryState::Uncertain {
                    attempt: *attempt,
                    discard_on_failure: true,
                })
            }
            (
                DeliveryState::Accepted { .. }
                | DeliveryState::Failed { .. }
                | DeliveryState::Discarded { .. },
                DeliveryEvent::WakePausedOrCancelled,
            ) => Err(TransitionError::Stale),
            (
                DeliveryState::Retryable {
                    attempt,
                    next_retry_at,
                },
                DeliveryEvent::RetryDue,
            ) => {
                if now < *next_retry_at {
                    return Err(TransitionError::Stale);
                }
                moved(DeliveryState::Pending {
                    next_attempt: attempt.saturating_add(1),
                })
            }
            (
                DeliveryState::Uncertain {
                    attempt: current,
                    discard_on_failure,
                },
                DeliveryEvent::Reconciled { attempt, outcome },
            ) if current == attempt => moved(settle(outcome, *attempt, *discard_on_failure, now)),
            // Fencing: reconciliation for any attempt but the uncertain one changes nothing.
            (
                DeliveryState::Pending { .. }
                | DeliveryState::Dispatching { .. }
                | DeliveryState::Retryable { .. }
                | DeliveryState::Accepted { .. }
                | DeliveryState::Failed { .. }
                | DeliveryState::Retired { .. }
                | DeliveryState::Uncertain { .. }
                | DeliveryState::Discarded { .. },
                DeliveryEvent::Reconciled { .. },
            ) => Err(TransitionError::Domain(WakeRefusal::StaleAttempt)),
            (DeliveryState::Uncertain { .. }, DeliveryEvent::DiscardedBy(caller)) => {
                if !caller.is_owner_or_creator(&delivery.creator) {
                    return Err(TransitionError::Domain(WakeRefusal::NotAuthorized));
                }
                moved(DeliveryState::Discarded {
                    possibly_delivered: true,
                })
            }
            (DeliveryState::Retired { attempt, .. }, DeliveryEvent::AdminRetry(approval)) => {
                if !approval.by.is_owner_or_creator(&delivery.creator) {
                    return Err(TransitionError::Domain(WakeRefusal::NotAuthorized));
                }
                if approval.delivery_id != delivery.delivery_id {
                    return Err(TransitionError::Domain(WakeRefusal::DeliverySuperseded));
                }
                moved(DeliveryState::Pending {
                    next_attempt: attempt.saturating_add(1),
                })
            }
            (DeliveryState::Retired { .. }, DeliveryEvent::AdminDiscard(caller)) => {
                if !caller.is_owner_or_creator(&delivery.creator) {
                    return Err(TransitionError::Domain(WakeRefusal::NotAuthorized));
                }
                moved(DeliveryState::Discarded {
                    possibly_delivered: false,
                })
            }
            (DeliveryState::Retryable { .. }, DeliveryEvent::Dispatched { .. })
            | (
                DeliveryState::Dispatching { .. }
                | DeliveryState::Accepted { .. }
                | DeliveryState::Failed { .. }
                | DeliveryState::Retired { .. }
                | DeliveryState::Uncertain { .. }
                | DeliveryState::Discarded { .. },
                DeliveryEvent::Dispatched { .. },
            )
            | (DeliveryState::Retired { .. }, DeliveryEvent::WakePausedOrCancelled)
            | (
                DeliveryState::Pending { .. }
                | DeliveryState::Dispatching { .. }
                | DeliveryState::Accepted { .. }
                | DeliveryState::Failed { .. }
                | DeliveryState::Retired { .. }
                | DeliveryState::Uncertain { .. }
                | DeliveryState::Discarded { .. },
                DeliveryEvent::RetryDue,
            )
            | (
                DeliveryState::Pending { .. }
                | DeliveryState::Dispatching { .. }
                | DeliveryState::Retryable { .. }
                | DeliveryState::Accepted { .. }
                | DeliveryState::Failed { .. }
                | DeliveryState::Retired { .. }
                | DeliveryState::Discarded { .. },
                DeliveryEvent::DiscardedBy(_),
            )
            | (
                DeliveryState::Pending { .. }
                | DeliveryState::Dispatching { .. }
                | DeliveryState::Retryable { .. }
                | DeliveryState::Accepted { .. }
                | DeliveryState::Failed { .. }
                | DeliveryState::Uncertain { .. }
                | DeliveryState::Discarded { .. },
                DeliveryEvent::AdminRetry(_) | DeliveryEvent::AdminDiscard(_),
            ) => Err(not_allowed()),
        }
    }

    fn transitions() -> &'static [Transition] {
        TRANSITIONS
    }

    fn next_due(delivery: &WakeDelivery) -> Option<EngineTime> {
        match delivery.state {
            DeliveryState::Retryable { next_retry_at, .. } => Some(next_retry_at),
            DeliveryState::Pending { .. }
            | DeliveryState::Dispatching { .. }
            | DeliveryState::Accepted { .. }
            | DeliveryState::Failed { .. }
            | DeliveryState::Retired { .. }
            | DeliveryState::Uncertain { .. }
            | DeliveryState::Discarded { .. } => None,
        }
    }
}

/// Where an outcome leaves an attempt. A late acceptance and uncertainty are always kept;
/// a known failure after pause or cancel is discarded and never retried; otherwise a
/// temporary failure gets one retry at the next mark and then retires, and a permanent one
/// fails at once.
fn settle(
    outcome: &HandoffOutcome,
    attempt: u32,
    discard_on_failure: bool,
    now: EngineTime,
) -> DeliveryState {
    let discarded = DeliveryState::Discarded {
        possibly_delivered: false,
    };
    match outcome {
        HandoffOutcome::Accepted { receipt } => DeliveryState::Accepted {
            receipt: receipt.clone(),
        },
        HandoffOutcome::Uncertain => DeliveryState::Uncertain {
            attempt,
            discard_on_failure,
        },
        HandoffOutcome::PermanentFailure { .. } | HandoffOutcome::KnownNotSubmitted { .. }
            if discard_on_failure =>
        {
            discarded
        }
        HandoffOutcome::PermanentFailure { reason } => DeliveryState::Failed { reason: *reason },
        HandoffOutcome::KnownNotSubmitted { reason } => {
            match (attempt, aligned_strictly_after(now, GRID_SECONDS)) {
                (1, Some(next_retry_at)) => DeliveryState::Retryable {
                    attempt,
                    next_retry_at,
                },
                (_, Some(_) | None) => DeliveryState::Retired {
                    attempt,
                    reason: *reason,
                },
            }
        }
    }
}

fn with_state(delivery: &WakeDelivery, state: DeliveryState) -> WakeDelivery {
    WakeDelivery {
        state,
        ..delivery.clone()
    }
}

macro_rules! edges {
    ($($from:literal $event:literal $to:literal $terminal:literal;)+) => {
        &[$(Transition { from: $from, event: $event, to: $to, terminal: $terminal }),+]
    };
}

const TRANSITIONS: &[Transition] = edges! {
    "pending" "dispatched" "dispatching" false;
    "dispatching" "outcome" "accepted" true;
    "dispatching" "outcome" "uncertain" false;
    "dispatching" "outcome" "failed" true;
    "dispatching" "outcome" "discarded" true;
    "dispatching" "outcome" "retryable" false;
    "dispatching" "outcome" "retired" false;
    "pending" "wake_paused_or_cancelled" "discarded" true;
    "retryable" "wake_paused_or_cancelled" "discarded" true;
    "dispatching" "wake_paused_or_cancelled" "dispatching" false;
    "uncertain" "wake_paused_or_cancelled" "uncertain" false;
    "retryable" "retry_due" "pending" false;
    "uncertain" "reconciled" "accepted" true;
    "uncertain" "reconciled" "uncertain" false;
    "uncertain" "reconciled" "failed" true;
    "uncertain" "reconciled" "discarded" true;
    "uncertain" "reconciled" "retryable" false;
    "uncertain" "reconciled" "retired" false;
    "uncertain" "discarded_by" "discarded" true;
    "retired" "admin_retry" "pending" false;
    "retired" "admin_discard" "discarded" true;
};

#[cfg(test)]
#[path = "s4a_delivery_machine_test.rs"]
mod tests;

#[cfg(test)]
#[path = "s4a_delivery_machine_property_test.rs"]
mod property_tests;

#[cfg(test)]
#[path = "s4a_delivery_wire_alignment_test.rs"]
mod wire_alignment_tests;
