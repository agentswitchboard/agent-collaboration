//! Hegel properties over arbitrary wake and delivery event sequences, run through a small
//! driver that applies each machine's effects to the other, as Central's driver does.
use super::*;
use crate::s4a_delivery_machine::{
    DeliveryEvent, DeliveryState, WakeDelivery, WakeDeliveryMachine,
};
use crate::s4a_delivery_rearm::rearm_retired_delivery;
use crate::s4a_handoff::{HandoffOutcome, PermanentFailure, TemporaryFailure};
use crate::s4a_test_fixtures::{
    SequenceIds, admitted, as_session, at, context, every, owner, receipt, request, until,
};
use crate::s4a_wake_model::OnExistingWake;
use crate::s4a_wake_rules::{WakeSlotHolder, admit_wake};
use central_engine_test_support::checked_step;
use chrono::Duration;
use hegel::generators as gs;
use workspace_model::automation_timing::{ExpiryRule, TimingRule};

fn caller(index: u8) -> WakeCaller {
    match index {
        0 => as_session("creator"),
        1 => as_session("target"),
        2 => owner(),
        _ => as_session("other"),
    }
}

fn handoff_outcome(index: u8) -> HandoffOutcome {
    match index {
        0 => HandoffOutcome::Accepted { receipt: receipt() },
        1 => HandoffOutcome::KnownNotSubmitted {
            reason: TemporaryFailure::MachineNotConnected,
        },
        2 => HandoffOutcome::PermanentFailure {
            reason: PermanentFailure::SessionGone,
        },
        _ => HandoffOutcome::Uncertain,
    }
}

fn is_sendable(state: &DeliveryState) -> bool {
    match state {
        DeliveryState::Pending { .. }
        | DeliveryState::Dispatching { .. }
        | DeliveryState::Retryable { .. }
        | DeliveryState::Uncertain {
            discard_on_failure: false,
            ..
        } => true,
        DeliveryState::Uncertain {
            discard_on_failure: true,
            ..
        }
        | DeliveryState::Accepted { .. }
        | DeliveryState::Failed { .. }
        | DeliveryState::Retired { .. }
        | DeliveryState::Discarded { .. } => false,
    }
}

/// One wake, its deliveries and the clock, advanced only through the two machines.
struct World {
    wake: TrackedWake,
    deliveries: Vec<WakeDelivery>,
    marked_for_discard: Vec<DeliveryId>,
    now: EngineTime,
    step: u64,
}

impl World {
    fn next_step(&mut self) -> u64 {
        self.step += 1;
        // Room for the three identifiers one firing mints, so no two steps share one.
        self.step * 16
    }

    fn apply_wake(&mut self, event: WakeEvent) {
        let before = self.wake.clone();
        let resuming = matches_resume(&event) && before.state == WakeState::Paused;
        let step = self.next_step();
        let Ok((next, effects)) = checked_step::<WakeMachine>(&before, event, self.now, step)
        else {
            return;
        };
        assert_eq!(
            next.definition, before.definition,
            "the definition never changes"
        );
        if let Some(first) = &before.first_fire {
            assert_eq!(
                next.first_fire.as_ref(),
                Some(first),
                "the first fire is kept"
            );
        }
        if resuming && next.state == WakeState::Active {
            assert!(
                next.next_due_at.is_some_and(|due| due >= self.now),
                "no paused tick replays"
            );
        }
        self.wake = next;
        for effect in effects {
            match effect {
                WakeEffect::CreateDelivery(new) => {
                    assert_eq!(before.state, WakeState::Active, "only an active wake fires");
                    assert!(
                        self.now < before.definition.expires_at,
                        "CO2: nothing at or after the end"
                    );
                    self.deliveries.push(WakeDelivery::pending(
                        new.delivery_id,
                        before.definition.creator.clone(),
                        new.handoff,
                    ));
                }
                WakeEffect::StopDelivery { delivery_id } => {
                    self.apply_delivery(&delivery_id, DeliveryEvent::WakePausedOrCancelled);
                }
                WakeEffect::NotifyWaiters(_) | WakeEffect::Report(_) => {}
            }
        }
    }

    fn apply_delivery(&mut self, delivery_id: &DeliveryId, event: DeliveryEvent) {
        let Some(index) = self
            .deliveries
            .iter()
            .position(|delivery| &delivery.delivery_id == delivery_id)
        else {
            return;
        };
        let step = self.next_step();
        let before = self.deliveries[index].clone();
        let Ok((next, _)) = checked_step::<WakeDeliveryMachine>(&before, event, self.now, step)
        else {
            return;
        };
        if let DeliveryState::Dispatching {
            discard_on_failure: true,
            ..
        }
        | DeliveryState::Uncertain {
            discard_on_failure: true,
            ..
        } = next.state
            && !self.marked_for_discard.contains(delivery_id)
        {
            self.marked_for_discard.push(delivery_id.clone());
        }
        if self.marked_for_discard.contains(delivery_id) {
            let retried_or_failed = match next.state {
                DeliveryState::Pending { .. }
                | DeliveryState::Retryable { .. }
                | DeliveryState::Retired { .. }
                | DeliveryState::Failed { .. } => true,
                DeliveryState::Dispatching { .. }
                | DeliveryState::Accepted { .. }
                | DeliveryState::Uncertain { .. }
                | DeliveryState::Discarded { .. } => false,
            };
            assert!(
                !retried_or_failed,
                "a delivery marked by pause or cancel is never retried: {:?}",
                next.state
            );
        }
        let view = next.state.wake_view();
        self.deliveries[index] = next;
        self.apply_wake(WakeEvent::DeliveryChanged {
            delivery_id: delivery_id.clone(),
            view,
        });
    }

    /// A coordinated re-arm. A refusal changes nothing.
    fn rearm(&mut self, index: usize, by: WakeCaller) {
        let delivery = self.deliveries[index].clone();
        let mut ids = SequenceIds(self.next_step());
        let Ok((wake, rearmed)) =
            rearm_retired_delivery(&self.wake, &delivery, &by, &mut context(self.now, &mut ids))
        else {
            return;
        };
        assert!(matches!(by, WakeCaller::Owner { .. }) || by == as_session("creator"));
        assert_eq!(
            index,
            self.deliveries.len() - 1,
            "only the wake's latest delivery is re-armed"
        );
        let was_retired = match delivery.state {
            DeliveryState::Retired { .. } => true,
            DeliveryState::Pending { .. }
            | DeliveryState::Dispatching { .. }
            | DeliveryState::Retryable { .. }
            | DeliveryState::Accepted { .. }
            | DeliveryState::Failed { .. }
            | DeliveryState::Uncertain { .. }
            | DeliveryState::Discarded { .. } => false,
        };
        assert!(was_retired, "only a retired delivery is re-armed");
        assert!(self.now < self.wake.definition.expires_at, "CO2");
        self.wake = wake;
        self.deliveries[index] = rearmed;
    }

    fn latest(&self) -> Option<WakeDelivery> {
        self.deliveries.last().cloned()
    }

    fn check_invariants(&self) {
        let sendable = self
            .deliveries
            .iter()
            .filter(|delivery| is_sendable(&delivery.state))
            .count();
        assert!(
            sendable <= 1,
            "R6: at most one delivery that may still be sent"
        );
        if let Some(latest) = self.deliveries.last() {
            let link = self.wake.delivery.as_ref().expect("a delivery is linked");
            assert_eq!(link.delivery_id, latest.delivery_id);
            assert_eq!(
                link.view,
                latest.state.wake_view(),
                "the wake's view keeps up"
            );
        }
        if !self.wake.state.holds_slot() {
            assert_eq!(
                WakeMachine::next_due(&self.wake),
                None,
                "an ended wake has no alarm"
            );
        }
    }
}

fn matches_resume(event: &WakeEvent) -> bool {
    match event {
        WakeEvent::Resume { .. } => true,
        WakeEvent::Pause { .. }
        | WakeEvent::Cancel { .. }
        | WakeEvent::Replace { .. }
        | WakeEvent::DueReached { .. }
        | WakeEvent::EndTimeReached
        | WakeEvent::DeliveryChanged { .. } => false,
    }
}

#[hegel::test]
fn wake_and_delivery_sequences_keep_every_s4a_invariant(case: hegel::TestCase) {
    let start = "2026-12-02T10:00:00Z";
    let wake = match case.draw(gs::integers::<u8>().max_value(2)) {
        0 => admitted("creator", every(300), until("2026-12-02T11:00:00Z"), start),
        1 => admitted(
            "creator",
            TimingRule::After { seconds: 900 },
            ExpiryRule::None,
            start,
        ),
        _ => admitted(
            "creator",
            TimingRule::Cron {
                expression: "*/10 * * * *".to_owned(),
                timezone: "America/New_York".to_owned(),
            },
            until("2026-12-02T11:00:00Z"),
            start,
        ),
    };
    let mut world = World {
        wake,
        deliveries: Vec::new(),
        marked_for_discard: Vec::new(),
        now: at(start),
        step: 0,
    };
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(60)) {
        let seconds = case.draw(gs::integers::<i64>().min_value(0).max_value(420));
        world.now += Duration::seconds(seconds);
        let latest = world.latest();
        match case.draw(gs::integers::<u8>().max_value(11)) {
            0 => world.apply_wake(WakeEvent::Pause {
                by: caller(case.draw(gs::integers::<u8>().max_value(3))),
            }),
            1 => world.apply_wake(WakeEvent::Resume {
                by: caller(case.draw(gs::integers::<u8>().max_value(3))),
            }),
            2 => world.apply_wake(WakeEvent::Cancel {
                by: caller(case.draw(gs::integers::<u8>().max_value(3))),
            }),
            3 | 4 => {
                if let Some(due) =
                    WakeMachine::next_due(&world.wake).filter(|due| *due <= world.now)
                {
                    let event = if world.wake.next_due_at == Some(due)
                        && world.wake.state == WakeState::Active
                    {
                        WakeEvent::DueReached { occurrence: due }
                    } else {
                        WakeEvent::EndTimeReached
                    };
                    world.apply_wake(event);
                }
            }
            5 => {
                if let Some(DeliveryState::Pending { next_attempt }) =
                    latest.as_ref().map(|found| found.state.clone())
                {
                    world.apply_delivery(
                        &latest.unwrap().delivery_id,
                        DeliveryEvent::Dispatched {
                            attempt: next_attempt,
                        },
                    );
                }
            }
            6 | 7 => {
                if let Some(found) = latest {
                    let current = match found.state {
                        DeliveryState::Dispatching { attempt, .. } => attempt,
                        DeliveryState::Pending { .. }
                        | DeliveryState::Retryable { .. }
                        | DeliveryState::Accepted { .. }
                        | DeliveryState::Failed { .. }
                        | DeliveryState::Retired { .. }
                        | DeliveryState::Uncertain { .. }
                        | DeliveryState::Discarded { .. } => 1,
                    };
                    // Sometimes a completion for an attempt that is no longer in flight.
                    let attempt = current + u32::from(case.draw(gs::integers::<u8>().max_value(1)));
                    let before = found.state.clone();
                    let outcome = handoff_outcome(case.draw(gs::integers::<u8>().max_value(3)));
                    world.apply_delivery(
                        &found.delivery_id,
                        DeliveryEvent::Outcome { attempt, outcome },
                    );
                    if attempt != current {
                        assert_eq!(
                            world.deliveries.last().unwrap().state,
                            before,
                            "a stale attempt changes nothing"
                        );
                    }
                }
            }
            8 => {
                if let Some(found) = latest {
                    let uncertain = match found.state {
                        DeliveryState::Uncertain { attempt, .. } => attempt,
                        DeliveryState::Pending { .. }
                        | DeliveryState::Dispatching { .. }
                        | DeliveryState::Retryable { .. }
                        | DeliveryState::Accepted { .. }
                        | DeliveryState::Failed { .. }
                        | DeliveryState::Retired { .. }
                        | DeliveryState::Discarded { .. } => 1,
                    };
                    let event = match case.draw(gs::integers::<u8>().max_value(2)) {
                        0 => DeliveryEvent::RetryDue,
                        // Sometimes evidence about an attempt that is not the uncertain one.
                        1 => DeliveryEvent::Reconciled {
                            attempt: uncertain
                                + u32::from(case.draw(gs::integers::<u8>().max_value(1))),
                            outcome: handoff_outcome(case.draw(gs::integers::<u8>().max_value(3))),
                        },
                        _ => DeliveryEvent::DiscardedBy(caller(
                            case.draw(gs::integers::<u8>().max_value(3)),
                        )),
                    };
                    world.apply_delivery(&found.delivery_id, event);
                }
            }
            9 => {
                let minute = case.draw(gs::integers::<i64>().min_value(0).max_value(70));
                world.apply_wake(WakeEvent::DueReached {
                    occurrence: at(start) + Duration::minutes(minute),
                });
            }
            // The owner, or someone else, re-arms the latest or a superseded delivery.
            10 if !world.deliveries.is_empty() => {
                let last = world.deliveries.len() - 1;
                let index = if case.draw(gs::integers::<u8>().max_value(1)) == 0 {
                    last
                } else {
                    case.draw(gs::integers::<usize>().max_value(last))
                };
                world.rearm(index, caller(case.draw(gs::integers::<u8>().max_value(3))));
            }
            _ => world.apply_wake(WakeEvent::EndTimeReached),
        }
        world.check_invariants();
    }
}

#[hegel::test]
fn concurrent_admissions_never_leave_two_wakes_in_one_slot(case: hegel::TestCase) {
    let mut now = at("2026-12-02T10:00:00Z");
    let mut wakes: Vec<TrackedWake> = Vec::new();
    for round in 0..case.draw(gs::integers::<u64>().min_value(1).max_value(25)) {
        now += Duration::seconds(case.draw(gs::integers::<i64>().min_value(0).max_value(120)));
        let holder = wakes.iter().find_map(WakeSlotHolder::of);
        let attempt = |by: u8, replace: bool, step: u64| {
            let by = caller(by);
            let mut asked = request(by.clone(), every(300), ExpiryRule::After { seconds: 3_600 });
            asked.on_existing = if replace {
                OnExistingWake::Replace
            } else {
                OnExistingWake::Refuse
            };
            (
                by,
                admit_wake(
                    asked,
                    holder.as_ref(),
                    &mut context(now, &mut SequenceIds(step)),
                ),
            )
        };
        // Two requests read the same slot before either is applied.
        let first = attempt(
            case.draw(gs::integers::<u8>().max_value(3)),
            case.draw(gs::integers::<u8>().max_value(1)) == 1,
            round * 64,
        );
        let second = attempt(
            case.draw(gs::integers::<u8>().max_value(3)),
            case.draw(gs::integers::<u8>().max_value(1)) == 1,
            round * 64 + 32,
        );
        for (by, admitted) in [first, second] {
            match admitted {
                Ok(admission) => {
                    if let Some(old) = admission.replaces {
                        let index = wakes
                            .iter()
                            .position(|wake| wake.definition.wake_id == old)
                            .expect("the replaced wake exists");
                        let replaced = WakeMachine::transition(
                            &wakes[index],
                            WakeEvent::Replace {
                                by,
                                replacement: admission.wake.definition.wake_id.clone(),
                            },
                            &mut context(now, &mut SequenceIds(round * 64 + 48)),
                        );
                        match replaced {
                            Ok((cancelled, _)) => {
                                assert_eq!(cancelled.state, WakeState::Cancelled);
                                wakes[index] = cancelled;
                            }
                            // The other request already took the slot: this one must re-read it.
                            Err(TransitionError::Stale) => continue,
                            Err(other) => {
                                panic!("an admitted replacement is authorized: {other:?}")
                            }
                        }
                    } else if wakes.iter().any(|wake| wake.state.holds_slot()) {
                        // Admitted against an empty slot another request filled first.
                        continue;
                    }
                    wakes.push(admission.wake);
                }
                Err(WakeRefusal::WakeExists {
                    existing_wake_id,
                    creator,
                }) => {
                    let holder = holder.as_ref().expect("only a taken slot is refused");
                    assert_eq!(existing_wake_id, holder.wake_id);
                    assert_eq!(creator, holder.creator);
                }
                Err(other) => panic!("unexpected refusal {other:?}"),
            }
            let holding = wakes.iter().filter(|wake| wake.state.holds_slot()).count();
            assert!(holding <= 1, "R4: one Active or Paused wake per session");
        }
        if case.draw(gs::integers::<u8>().max_value(3)) == 0
            && let Some(index) = wakes.iter().position(|wake| wake.state.holds_slot())
            && let Ok((next, _)) = WakeMachine::transition(
                &wakes[index],
                WakeEvent::Cancel {
                    by: caller(case.draw(gs::integers::<u8>().max_value(3))),
                },
                &mut context(now, &mut SequenceIds(round * 64 + 56)),
            )
        {
            wakes[index] = next;
        }
    }
}

#[path = "s4a_wake_supersession_property_test.rs"]
mod supersession_tests;
