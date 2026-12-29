#![deny(clippy::wildcard_enum_match_arm)]
//! The S4a wake machine (R4, R6, R7, CO1, CO2): pause, resume, cancel, replace, firing with
//! collapse of missed ticks, and the end of every wake. Pure: time and identifiers come in
//! through the context; deliveries are effects the driver persists.
use crate::s4a_handoff::{HandoffRequest, WakeOrigin};
use crate::s4a_wake_model::{
    DeliveryView, TrackedWake, WakeCaller, WakeDeliveryLink, WakeFirstFire, WakeRefusal, mint,
};
use crate::s4a_wake_rules::{occurrence_after, occurrence_at_or_after};
use central_engine_model::{
    Context, EngineTime, EventTag, Machine, MachineKind, StateTag, Transition, TransitionError,
};
use workspace_ids::WakeId;
use workspace_model::automation_timing::{DeliveryId, FinishReason, OccurrenceId, WakeState};

pub struct WakeMachine;

impl StateTag for TrackedWake {
    fn state_tag(&self) -> &'static str {
        match self.state {
            WakeState::Active => "active",
            WakeState::Paused => "paused",
            WakeState::Cancelled => "cancelled",
            WakeState::Finished {
                reason: FinishReason::Completed,
            } => "finished_completed",
            WakeState::Finished {
                reason: FinishReason::TimeLimit,
            } => "finished_time_limit",
        }
    }
    fn is_terminal(&self) -> bool {
        !self.state.holds_slot()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WakeEvent {
    Pause {
        by: WakeCaller,
    },
    Resume {
        by: WakeCaller,
    },
    Cancel {
        by: WakeCaller,
    },
    /// An authorized admission took this wake's slot for `replacement`.
    Replace {
        by: WakeCaller,
        replacement: WakeId,
    },
    /// The alarm for the stored next occurrence went off.
    DueReached {
        occurrence: EngineTime,
    },
    /// The alarm for the wake's exclusive end went off.
    EndTimeReached,
    /// The wake's delivery moved; the driver reports each delivery transition back.
    DeliveryChanged {
        delivery_id: DeliveryId,
        view: DeliveryView,
    },
}

impl EventTag for WakeEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Pause { .. } => "pause",
            Self::Resume { .. } => "resume",
            Self::Cancel { .. } => "cancel",
            Self::Replace { .. } => "replace",
            Self::DueReached { .. } => "due_reached",
            Self::EndTimeReached => "end_time_reached",
            Self::DeliveryChanged { .. } => "delivery_changed",
        }
    }
}

/// A delivery the driver writes as `Pending`, with identifiers minted before it exists.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewWakeDelivery {
    pub delivery_id: DeliveryId,
    pub handoff: HandoffRequest,
}

/// How a wait for the wake's first fire ends.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WaitOutcome {
    Fired {
        occurrence_id: OccurrenceId,
        due_at: EngineTime,
    },
    Paused,
    Cancelled,
    FinishedWithoutFiring,
    TimeLimitWithoutFiring,
}

/// What became of the wake's latest delivery, said honestly: accepted input is never recalled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeliveryReport {
    NoDelivery,
    /// It has not left Central yet and still will.
    Pending,
    /// It had not left Central and never will.
    Dropped,
    /// A hand-off is in flight; a known failure discards it, a late acceptance stands.
    InProgress,
    /// It may have been delivered; nothing will retry it.
    Uncertain,
    /// The session already accepted it; it stays with the session.
    Accepted,
    NotDelivered,
    /// It was discarded after a hand-off whose result was lost: the session may already have it.
    DiscardedPossiblyDelivered,
}

/// The answer to pause, resume, cancel and replace.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WakeReport {
    pub state: WakeState,
    pub delivery: DeliveryReport,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WakeEffect {
    CreateDelivery(NewWakeDelivery),
    /// Feed `WakePausedOrCancelled` to this delivery.
    StopDelivery {
        delivery_id: DeliveryId,
    },
    NotifyWaiters(WaitOutcome),
    Report(WakeReport),
}

type Step = Result<(TrackedWake, Vec<WakeEffect>), TransitionError<WakeRefusal>>;

impl Machine for WakeMachine {
    const KIND: MachineKind = MachineKind("s4a_wake");
    type State = TrackedWake;
    type Event = WakeEvent;
    type Effect = WakeEffect;
    type Error = WakeRefusal;

    fn transition(wake: &TrackedWake, event: WakeEvent, context: &mut Context<'_>) -> Step {
        let now = context.now;
        match event {
            WakeEvent::Pause { by } => lifecycle(wake, &by, now, pause),
            WakeEvent::Resume { by } => lifecycle(wake, &by, now, |wake| resume(wake, now)),
            WakeEvent::Cancel { by } => lifecycle(wake, &by, now, cancel),
            WakeEvent::Replace { by, replacement: _ } => {
                lifecycle(wake, &by, now, |wake| match wake.state {
                    WakeState::Active | WakeState::Paused => cancel(wake),
                    // The slot is already free; the admission must read it again.
                    WakeState::Cancelled | WakeState::Finished { .. } => {
                        Err(TransitionError::Stale)
                    }
                })
            }
            WakeEvent::DueReached { occurrence } => due_reached(wake, occurrence, context),
            WakeEvent::EndTimeReached => match wake.state {
                WakeState::Active | WakeState::Paused
                    if context.now >= wake.definition.expires_at =>
                {
                    Ok(time_limit(wake))
                }
                WakeState::Active
                | WakeState::Paused
                | WakeState::Cancelled
                | WakeState::Finished { .. } => Err(TransitionError::Stale),
            },
            WakeEvent::DeliveryChanged { delivery_id, view } => {
                let mut next = wake.clone();
                match next.delivery.as_mut() {
                    Some(link) if link.delivery_id == delivery_id => link.view = view,
                    Some(_) | None => return Err(TransitionError::Stale),
                }
                Ok((next, vec![]))
            }
        }
    }

    fn transitions() -> &'static [Transition] {
        TRANSITIONS
    }

    fn next_due(wake: &TrackedWake) -> Option<EngineTime> {
        match wake.state {
            WakeState::Active => wake
                .next_due_at
                .map(|due| due.min(wake.definition.expires_at)),
            WakeState::Paused => Some(wake.definition.expires_at),
            WakeState::Cancelled | WakeState::Finished { .. } => None,
        }
    }
}

fn authorize(wake: &TrackedWake, by: &WakeCaller) -> Result<(), TransitionError<WakeRefusal>> {
    if by.may_manage(&wake.definition.creator, &wake.definition.message.target) {
        Ok(())
    } else {
        Err(TransitionError::Domain(WakeRefusal::NotAuthorized))
    }
}

/// Pause, resume, cancel and replace: the caller must be allowed, and a wake that still holds
/// its slot but is already past its end finishes on the time limit first, whichever command
/// arrives, exactly as if the end-time alarm had run before it. A replacement then finds the
/// slot free.
fn lifecycle(
    wake: &TrackedWake,
    by: &WakeCaller,
    now: EngineTime,
    command: impl FnOnce(&TrackedWake) -> Step,
) -> Step {
    authorize(wake, by)?;
    if wake.state.holds_slot() && now >= wake.definition.expires_at {
        return Ok(reported_time_limit(wake));
    }
    command(wake)
}

fn pause(wake: &TrackedWake) -> Step {
    match wake.state {
        WakeState::Active => {
            let mut next = wake.clone();
            next.state = WakeState::Paused;
            let mut effects = Vec::new();
            let delivery = stop_open_delivery(&mut next, &mut effects);
            notify_unfired(&next, WaitOutcome::Paused, &mut effects);
            effects.push(report(&next, delivery));
            Ok((next, effects))
        }
        WakeState::Paused => Ok(unchanged(wake)),
        WakeState::Cancelled | WakeState::Finished { .. } => {
            Err(TransitionError::Domain(WakeRefusal::InvalidState {
                current: wake.state,
                required: WakeState::Active,
            }))
        }
    }
}

fn resume(wake: &TrackedWake, now: EngineTime) -> Step {
    match wake.state {
        WakeState::Active => Ok(unchanged(wake)),
        WakeState::Paused => {
            // Paused ticks are skipped, never replayed; anchor, timing and end are unchanged.
            let from = wake.next_due_at.map_or(now, |due| due.max(now));
            let next_due = occurrence_at_or_after(&wake.definition, from)
                .map_err(|_| TransitionError::Domain(WakeRefusal::NoOccurrence))?;
            let mut next = wake.clone();
            let mut effects = Vec::new();
            match next_due {
                Some(due) => {
                    next.state = WakeState::Active;
                    next.next_due_at = Some(due);
                }
                None => {
                    next.state = WakeState::Finished {
                        reason: FinishReason::Completed,
                    };
                    next.next_due_at = None;
                    notify_unfired(&next, WaitOutcome::FinishedWithoutFiring, &mut effects);
                }
            }
            effects.push(report(&next, delivery_report(&next)));
            Ok((next, effects))
        }
        WakeState::Cancelled | WakeState::Finished { .. } => {
            Err(TransitionError::Domain(WakeRefusal::InvalidState {
                current: wake.state,
                required: WakeState::Paused,
            }))
        }
    }
}

fn cancel(wake: &TrackedWake) -> Step {
    match wake.state {
        WakeState::Active | WakeState::Paused => {
            let mut next = wake.clone();
            next.state = WakeState::Cancelled;
            next.next_due_at = None;
            let mut effects = Vec::new();
            let delivery = stop_open_delivery(&mut next, &mut effects);
            notify_unfired(&next, WaitOutcome::Cancelled, &mut effects);
            effects.push(report(&next, delivery));
            Ok((next, effects))
        }
        WakeState::Cancelled | WakeState::Finished { .. } => Ok(unchanged(wake)),
    }
}

fn due_reached(wake: &TrackedWake, occurrence: EngineTime, context: &mut Context<'_>) -> Step {
    let now = context.now;
    let expires_at = wake.definition.expires_at;
    match wake.state {
        WakeState::Active => {}
        // A paused wake skips its ticks but still ends on time.
        WakeState::Paused if now >= expires_at => return Ok(time_limit(wake)),
        WakeState::Paused | WakeState::Cancelled | WakeState::Finished { .. } => {
            return Err(TransitionError::Stale);
        }
    }
    if wake.next_due_at != Some(occurrence) || now < occurrence {
        return Err(TransitionError::Stale);
    }
    // CO2: nothing fires at or after the end.
    if now >= expires_at || occurrence >= expires_at {
        return Ok(time_limit(wake));
    }
    let no_occurrence = |_| TransitionError::Domain(WakeRefusal::NoOccurrence);
    // R6: every tick already due, the one at this very instant included, collapses into this
    // one; the next due time is strictly after now.
    let mut covered_through_at = occurrence;
    let mut next_due = occurrence_after(&wake.definition, occurrence).map_err(no_occurrence)?;
    while let Some(missed) = next_due.filter(|due| *due <= now) {
        covered_through_at = missed;
        next_due = occurrence_after(&wake.definition, missed).map_err(no_occurrence)?;
    }
    let mut next = wake.clone();
    let mut effects = Vec::new();
    match next.delivery.as_mut() {
        Some(link) if link.view.is_open() => link.covered_through_at = covered_through_at,
        prior_link => {
            if let Some(link) = prior_link
                && link.view == DeliveryView::Uncertain
            {
                effects.push(WakeEffect::StopDelivery {
                    delivery_id: link.delivery_id.clone(),
                });
            }
            let occurrence_id: OccurrenceId = mint(context.ids).map_err(TransitionError::Domain)?;
            let delivery_id: DeliveryId = mint(context.ids).map_err(TransitionError::Domain)?;
            let message_id = mint(context.ids).map_err(TransitionError::Domain)?;
            let message = &wake.definition.message;
            effects.push(WakeEffect::CreateDelivery(NewWakeDelivery {
                delivery_id: delivery_id.clone(),
                handoff: HandoffRequest {
                    message_id,
                    target: message.target.clone(),
                    text: message.text.clone(),
                    delivery: message.delivery,
                    generation_guard: message.generation_guard.clone(),
                    origin: WakeOrigin {
                        wake_id: wake.definition.wake_id.clone(),
                        occurrence_id: occurrence_id.clone(),
                    },
                },
            }));
            if next.first_fire.is_none() {
                effects.push(WakeEffect::NotifyWaiters(WaitOutcome::Fired {
                    occurrence_id: occurrence_id.clone(),
                    due_at: occurrence,
                }));
                next.first_fire = Some(WakeFirstFire {
                    occurrence_id: occurrence_id.clone(),
                    due_at: occurrence,
                    fired_at: now,
                });
            }
            next.delivery = Some(WakeDeliveryLink {
                delivery_id,
                occurrence_id,
                covered_through_at,
                view: DeliveryView::Undispatched,
            });
        }
    }
    // A delivery still pending when the last occurrence fires continues to its own outcome.
    next.next_due_at = next_due;
    if next_due.is_none() {
        next.state = WakeState::Finished {
            reason: FinishReason::Completed,
        };
    }
    Ok((next, effects))
}

/// The wake reached its end: undelivered work is dropped and no stale delivery is created.
fn time_limit(wake: &TrackedWake) -> (TrackedWake, Vec<WakeEffect>) {
    let mut next = wake.clone();
    next.state = WakeState::Finished {
        reason: FinishReason::TimeLimit,
    };
    next.next_due_at = None;
    let mut effects = Vec::new();
    stop_open_delivery(&mut next, &mut effects);
    notify_unfired(&next, WaitOutcome::TimeLimitWithoutFiring, &mut effects);
    (next, effects)
}

/// A lifecycle command that finds the wake past its end finishes it and says so.
fn reported_time_limit(wake: &TrackedWake) -> (TrackedWake, Vec<WakeEffect>) {
    let (next, mut effects) = time_limit(wake);
    effects.push(report(&next, delivery_report(&next)));
    (next, effects)
}

/// Drops an undispatched delivery and marks an in-flight or uncertain one to be discarded on
/// a known failure; reports what the latest delivery was.
fn stop_open_delivery(wake: &mut TrackedWake, effects: &mut Vec<WakeEffect>) -> DeliveryReport {
    let Some(link) = wake.delivery.as_mut() else {
        return DeliveryReport::NoDelivery;
    };
    let report = match link.view {
        DeliveryView::Undispatched => {
            link.view = DeliveryView::NotDelivered {
                reason: Some(workspace_model::s4a_wake_wire::WakeDeliveryFailureReason::Discarded),
            };
            DeliveryReport::Dropped
        }
        DeliveryView::Dispatching => DeliveryReport::InProgress,
        DeliveryView::Uncertain => DeliveryReport::Uncertain,
        DeliveryView::Accepted => return DeliveryReport::Accepted,
        DeliveryView::NotDelivered { .. } => return DeliveryReport::NotDelivered,
        DeliveryView::DiscardedPossiblyDelivered => {
            return DeliveryReport::DiscardedPossiblyDelivered;
        }
    };
    effects.push(WakeEffect::StopDelivery {
        delivery_id: link.delivery_id.clone(),
    });
    report
}

fn delivery_report(wake: &TrackedWake) -> DeliveryReport {
    match wake.delivery.as_ref().map(|link| link.view) {
        None => DeliveryReport::NoDelivery,
        Some(DeliveryView::Undispatched) => DeliveryReport::Pending,
        Some(DeliveryView::Dispatching) => DeliveryReport::InProgress,
        Some(DeliveryView::Uncertain) => DeliveryReport::Uncertain,
        Some(DeliveryView::Accepted) => DeliveryReport::Accepted,
        Some(DeliveryView::NotDelivered { .. }) => DeliveryReport::NotDelivered,
        Some(DeliveryView::DiscardedPossiblyDelivered) => {
            DeliveryReport::DiscardedPossiblyDelivered
        }
    }
}

/// Waiters wait for the first fire only; once the wake has fired there is no one to tell.
fn notify_unfired(wake: &TrackedWake, outcome: WaitOutcome, effects: &mut Vec<WakeEffect>) {
    if wake.first_fire.is_none() {
        effects.push(WakeEffect::NotifyWaiters(outcome));
    }
}

fn report(wake: &TrackedWake, delivery: DeliveryReport) -> WakeEffect {
    WakeEffect::Report(WakeReport {
        state: wake.state,
        delivery,
    })
}

/// Repeating an action that already holds succeeds without change and reports the state.
fn unchanged(wake: &TrackedWake) -> (TrackedWake, Vec<WakeEffect>) {
    (wake.clone(), vec![report(wake, delivery_report(wake))])
}

macro_rules! edges {
    ($($from:literal $event:literal $to:literal $terminal:literal;)+) => {
        &[$(Transition { from: $from, event: $event, to: $to, terminal: $terminal }),+]
    };
}

const TRANSITIONS: &[Transition] = edges! {
    "active" "pause" "paused" false;
    "active" "pause" "finished_time_limit" true;
    "paused" "pause" "paused" false;
    "paused" "pause" "finished_time_limit" true;
    "active" "resume" "active" false;
    "active" "resume" "finished_time_limit" true;
    "paused" "resume" "active" false;
    "paused" "resume" "finished_completed" true;
    "paused" "resume" "finished_time_limit" true;
    "active" "cancel" "cancelled" true;
    "active" "cancel" "finished_time_limit" true;
    "paused" "cancel" "cancelled" true;
    "paused" "cancel" "finished_time_limit" true;
    "cancelled" "cancel" "cancelled" true;
    "finished_completed" "cancel" "finished_completed" true;
    "finished_time_limit" "cancel" "finished_time_limit" true;
    "active" "replace" "cancelled" true;
    "active" "replace" "finished_time_limit" true;
    "paused" "replace" "cancelled" true;
    "paused" "replace" "finished_time_limit" true;
    "active" "due_reached" "active" false;
    "active" "due_reached" "finished_completed" true;
    "active" "due_reached" "finished_time_limit" true;
    "paused" "due_reached" "finished_time_limit" true;
    "active" "end_time_reached" "finished_time_limit" true;
    "paused" "end_time_reached" "finished_time_limit" true;
    "active" "delivery_changed" "active" false;
    "paused" "delivery_changed" "paused" false;
    "cancelled" "delivery_changed" "cancelled" true;
    "finished_completed" "delivery_changed" "finished_completed" true;
    "finished_time_limit" "delivery_changed" "finished_time_limit" true;
};

#[cfg(test)]
#[path = "s4a_wake_machine_test.rs"]
mod tests;

#[cfg(test)]
#[path = "s4a_wake_machine_property_test.rs"]
mod property_tests;

#[cfg(test)]
#[path = "s4a_wake_machine_boundary_test.rs"]
mod boundary_tests;
