//! Every R6, R7, CO1 and CO2 row of the wake machine, and its declared table.
use super::{
    DeliveryId, DeliveryReport, DeliveryView, FinishReason, NewWakeDelivery, TrackedWake,
    TransitionError, WaitOutcome, WakeEffect, WakeEvent, WakeMachine, WakeRefusal, WakeReport,
    WakeState,
};
use crate::s4a_test_fixtures::{
    SequenceIds, VersionFourIds, admitted, as_session, at, context, owner, repeating,
};
use crate::s4a_wake_model::WakeCreator;
use central_engine_model::{Machine, check_transitions};
use workspace_model::automation_timing::{ExpiryRule, TimingRule};

const LEGACY_FAILURE: DeliveryView = DeliveryView::NotDelivered { reason: None };
type Outcome = Result<(TrackedWake, Vec<WakeEffect>), TransitionError<WakeRefusal>>;

fn step(wake: &TrackedWake, event: WakeEvent, now: &str) -> Outcome {
    WakeMachine::transition(wake, event, &mut context(at(now), &mut SequenceIds(0x500)))
}

fn ok(wake: &TrackedWake, event: WakeEvent, now: &str) -> (TrackedWake, Vec<WakeEffect>) {
    step(wake, event, now).unwrap_or_else(|error| panic!("fixture: {error:?}"))
}

fn due(minute: &str) -> WakeEvent {
    WakeEvent::DueReached {
        occurrence: at(&format!("2026-12-02T{minute}:00Z")),
    }
}

fn pause() -> WakeEvent {
    WakeEvent::Pause { by: owner() }
}
fn resume() -> WakeEvent {
    WakeEvent::Resume { by: owner() }
}
fn cancel() -> WakeEvent {
    WakeEvent::Cancel { by: owner() }
}

fn one_shot_at(minute: &str) -> TrackedWake {
    admitted(
        "creator",
        TimingRule::At {
            at: at(&format!("2026-12-02T{minute}:00Z")),
        },
        ExpiryRule::None,
        "2026-12-02T10:00:00Z",
    )
}

/// A repeating wake that fired at 10:05 and whose delivery is in `view`.
fn fired(view: DeliveryView) -> TrackedWake {
    let (mut wake, _) = ok(&repeating("creator"), due("10:05"), "2026-12-02T10:05:00Z");
    let link = wake
        .delivery
        .as_mut()
        .unwrap_or_else(|| panic!("missing delivery"));
    link.view = view;
    wake
}

fn delivery_id(wake: &TrackedWake) -> DeliveryId {
    let link = wake
        .delivery
        .as_ref()
        .unwrap_or_else(|| panic!("missing delivery"));
    link.delivery_id.clone()
}

fn created(effects: &[WakeEffect]) -> Vec<&NewWakeDelivery> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            WakeEffect::CreateDelivery(new) => Some(new),
            WakeEffect::StopDelivery { .. }
            | WakeEffect::NotifyWaiters(_)
            | WakeEffect::Report(_) => None,
        })
        .collect()
}

fn finished(reason: FinishReason) -> WakeState {
    WakeState::Finished { reason }
}

#[test]
fn every_wake_state_and_event_pair_matches_the_declared_edges() {
    // One clock (10:10) for every case; each fixture is shaped to reach its edges at it.
    let mut ended = repeating("creator");
    ended.definition.expires_at = at("2026-12-02T10:10:00Z");
    let mut paused = repeating("creator");
    paused.state = WakeState::Paused;
    let mut paused_ended = ended.clone();
    paused_ended.state = WakeState::Paused;
    let mut paused_one_shot = one_shot_at("10:05");
    paused_one_shot.state = WakeState::Paused;
    let mut active_at_ten = repeating("creator");
    active_at_ten.next_due_at = Some(at("2026-12-02T10:10:00Z"));
    let mut states = vec![
        active_at_ten,
        one_shot_at("10:10"),
        ended,
        paused,
        paused_ended,
        paused_one_shot,
    ];
    for state in [
        WakeState::Cancelled,
        finished(FinishReason::Completed),
        finished(FinishReason::TimeLimit),
    ] {
        let mut wake = repeating("creator");
        wake.state = state;
        states.push(wake);
    }
    let link = fired(DeliveryView::Undispatched).delivery;
    for wake in &mut states {
        if wake.delivery.is_none() {
            wake.delivery.clone_from(&link);
        }
    }
    let changed = WakeEvent::DeliveryChanged {
        delivery_id: link.unwrap().delivery_id,
        view: DeliveryView::Accepted,
    };
    let events = [
        pause(),
        resume(),
        cancel(),
        WakeEvent::Replace {
            by: owner(),
            replacement: "01890f2e-7b4c-7cc0-98c4-0000000000e1".parse().unwrap(),
        },
        due("10:05"),
        due("10:10"),
        WakeEvent::EndTimeReached,
        changed,
    ];
    let cases = states
        .iter()
        .flat_map(|wake| events.iter().map(|event| (wake.clone(), event.clone())));
    assert_eq!(
        check_transitions::<WakeMachine>(
            cases,
            &mut context(at("2026-12-02T10:10:00Z"), &mut SequenceIds(0x600))
        ),
        Ok(())
    );
}

#[test]
fn r7_pause_drops_an_undispatched_delivery_and_tells_first_fire_waiters() {
    let (paused, effects) = ok(&repeating("creator"), pause(), "2026-12-02T10:01:00Z");
    assert_eq!(paused.state, WakeState::Paused);
    assert_eq!(
        effects,
        [
            WakeEffect::NotifyWaiters(WaitOutcome::Paused),
            WakeEffect::Report(WakeReport {
                state: WakeState::Paused,
                delivery: DeliveryReport::NoDelivery,
            }),
        ]
    );
    let wake = fired(DeliveryView::Undispatched);
    let (paused, effects) = ok(&wake, pause(), "2026-12-02T10:06:00Z");
    assert_eq!(
        paused.delivery.as_ref().unwrap().view,
        DeliveryView::NotDelivered {
            reason: Some(workspace_model::s4a_wake_wire::WakeDeliveryFailureReason::Discarded)
        }
    );
    assert_eq!(
        effects,
        [
            WakeEffect::StopDelivery {
                delivery_id: delivery_id(&wake)
            },
            WakeEffect::Report(WakeReport {
                state: WakeState::Paused,
                delivery: DeliveryReport::Dropped,
            }),
        ],
        "a wake that already fired has no first-fire waiters"
    );
}

#[test]
fn r7_pause_or_cancel_during_dispatch_marks_the_delivery_and_never_recalls_acceptance() {
    for (view, report, stops) in [
        (DeliveryView::Dispatching, DeliveryReport::InProgress, true),
        (DeliveryView::Uncertain, DeliveryReport::Uncertain, true),
        (DeliveryView::Accepted, DeliveryReport::Accepted, false),
        (LEGACY_FAILURE, DeliveryReport::NotDelivered, false),
        (
            DeliveryView::DiscardedPossiblyDelivered,
            DeliveryReport::DiscardedPossiblyDelivered,
            false,
        ),
    ] {
        let wake = fired(view);
        for (event, state) in [
            (pause(), WakeState::Paused),
            (cancel(), WakeState::Cancelled),
        ] {
            let (next, effects) = ok(&wake, event, "2026-12-02T10:06:00Z");
            assert_eq!(next.state, state);
            assert_eq!(
                next.delivery.as_ref().unwrap().view,
                view,
                "the view waits for the delivery"
            );
            let mut expected = Vec::new();
            if stops {
                expected.push(WakeEffect::StopDelivery {
                    delivery_id: delivery_id(&wake),
                });
            }
            expected.push(WakeEffect::Report(WakeReport {
                state,
                delivery: report,
            }));
            assert_eq!(effects, expected, "{view:?}");
        }
    }
}

#[test]
fn r7_resume_keeps_anchor_timing_and_end_and_never_replays_paused_ticks() {
    let (paused, _) = ok(
        &fired(DeliveryView::Accepted),
        pause(),
        "2026-12-02T10:06:00Z",
    );
    assert_eq!(paused.next_due_at, Some(at("2026-12-02T10:10:00Z")));
    let (resumed, effects) = ok(&paused, resume(), "2026-12-02T10:22:00Z");
    assert_eq!(resumed.state, WakeState::Active);
    assert_eq!(resumed.definition, paused.definition);
    assert_eq!(resumed.next_due_at, Some(at("2026-12-02T10:25:00Z")));
    assert!(created(&effects).is_empty());
    // Resuming before the frozen next tick keeps it; it is never moved earlier.
    let (early, _) = ok(&paused, resume(), "2026-12-02T10:07:00Z");
    assert_eq!(early.next_due_at, Some(at("2026-12-02T10:10:00Z")));
    let (on_the_tick, _) = ok(&paused, resume(), "2026-12-02T10:15:00Z");
    assert_eq!(on_the_tick.next_due_at, Some(at("2026-12-02T10:15:00Z")));
}

#[test]
fn r3_r7_a_paused_one_shot_keeps_its_slot_then_finishes_without_firing_on_resume() {
    let (paused, _) = ok(&one_shot_at("10:05"), pause(), "2026-12-02T10:01:00Z");
    assert!(paused.state.holds_slot());
    assert_eq!(
        step(&paused, due("10:05"), "2026-12-02T10:05:00Z"),
        Err(TransitionError::Stale)
    );
    let (resumed, effects) = ok(&paused, resume(), "2026-12-02T10:06:00Z");
    assert_eq!(resumed.state, finished(FinishReason::Completed));
    assert_eq!(resumed.next_due_at, None);
    assert_eq!(
        effects,
        [
            WakeEffect::NotifyWaiters(WaitOutcome::FinishedWithoutFiring),
            WakeEffect::Report(WakeReport {
                state: finished(FinishReason::Completed),
                delivery: DeliveryReport::NoDelivery,
            }),
        ]
    );
}

#[test]
fn r3_r7_a_paused_wake_ends_on_time_and_creates_no_stale_delivery() {
    let (paused, _) = ok(&repeating("creator"), pause(), "2026-12-02T10:01:00Z");
    assert_eq!(
        WakeMachine::next_due(&paused),
        Some(at("2026-12-02T10:30:00Z"))
    );
    assert_eq!(
        step(&paused, WakeEvent::EndTimeReached, "2026-12-02T10:29:59Z"),
        Err(TransitionError::Stale)
    );
    for event in [WakeEvent::EndTimeReached, due("10:05"), resume()] {
        let (ended, effects) = ok(&paused, event, "2026-12-02T10:30:00Z");
        assert_eq!(ended.state, finished(FinishReason::TimeLimit));
        assert!(created(&effects).is_empty());
        assert!(!ended.state.holds_slot());
    }
}

#[test]
fn r7_cancel_and_authorized_replace_end_the_wake_and_repeats_succeed_unchanged() {
    let wake = fired(DeliveryView::Undispatched);
    let replace = |by| WakeEvent::Replace {
        by,
        replacement: "01890f2e-7b4c-7cc0-98c4-0000000000e1".parse().unwrap(),
    };
    for event in [
        cancel(),
        replace(as_session("creator")),
        replace(as_session("target")),
    ] {
        let (cancelled, effects) = ok(&wake, event, "2026-12-02T10:06:00Z");
        assert_eq!(cancelled.state, WakeState::Cancelled);
        assert_eq!(cancelled.next_due_at, None);
        assert_eq!(
            effects.last(),
            Some(&WakeEffect::Report(WakeReport {
                state: WakeState::Cancelled,
                delivery: DeliveryReport::Dropped,
            }))
        );
        let (again, effects) = ok(&cancelled, cancel(), "2026-12-02T10:07:00Z");
        assert_eq!(again, cancelled);
        assert_eq!(effects.len(), 1, "only the report");
        assert_eq!(
            step(&cancelled, replace(owner()), "2026-12-02T10:07:00Z"),
            Err(TransitionError::Stale)
        );
    }
    for reason in [FinishReason::Completed, FinishReason::TimeLimit] {
        let mut ended = wake.clone();
        ended.state = finished(reason);
        let (again, effects) = ok(&ended, cancel(), "2026-12-02T10:07:00Z");
        assert_eq!(again, ended);
        assert_eq!(
            effects,
            [WakeEffect::Report(WakeReport {
                state: finished(reason),
                delivery: DeliveryReport::Pending,
            })],
            "a finished one-shot's pending delivery continues"
        );
    }
}

#[test]
fn r7_repeated_pause_and_resume_hold_and_finished_wakes_are_not_revived() {
    let (paused, _) = ok(&repeating("creator"), pause(), "2026-12-02T10:01:00Z");
    assert_eq!(ok(&paused, pause(), "2026-12-02T10:02:00Z").0, paused);
    let active = repeating("creator");
    assert_eq!(ok(&active, resume(), "2026-12-02T10:02:00Z").0, active);
    for state in [
        WakeState::Cancelled,
        finished(FinishReason::Completed),
        finished(FinishReason::TimeLimit),
    ] {
        let mut ended = repeating("creator");
        ended.state = state;
        assert_eq!(
            step(&ended, resume(), "2026-12-02T10:02:00Z"),
            Err(TransitionError::Domain(WakeRefusal::InvalidState {
                current: state,
                required: WakeState::Paused,
            }))
        );
        assert_eq!(
            step(&ended, pause(), "2026-12-02T10:02:00Z"),
            Err(TransitionError::Domain(WakeRefusal::InvalidState {
                current: state,
                required: WakeState::Active,
            }))
        );
    }
}

#[test]
fn r7_ms10_only_the_creator_the_target_or_the_owner_may_manage_a_wake() {
    let wake = repeating("creator");
    for by in [as_session("creator"), as_session("target"), owner()] {
        for event in [
            WakeEvent::Pause { by: by.clone() },
            WakeEvent::Resume { by: by.clone() },
            WakeEvent::Cancel { by: by.clone() },
        ] {
            assert!(step(&wake, event, "2026-12-02T10:01:00Z").is_ok());
        }
    }
    let other = as_session("other");
    for event in [
        WakeEvent::Pause { by: other.clone() },
        WakeEvent::Resume { by: other.clone() },
        WakeEvent::Cancel { by: other.clone() },
        WakeEvent::Replace {
            by: other,
            replacement: "01890f2e-7b4c-7cc0-98c4-0000000000e1".parse().unwrap(),
        },
    ] {
        assert_eq!(
            step(&wake, event, "2026-12-02T10:01:00Z"),
            Err(TransitionError::Domain(WakeRefusal::NotAuthorized))
        );
    }
    let mut owned = repeating("creator");
    owned.definition.creator = WakeCreator::Owner {
        person_id: "01890f2e-7b4c-7cc0-98c4-0000000000bb".parse().unwrap(),
    };
    assert_eq!(
        step(
            &owned,
            WakeEvent::Pause {
                by: as_session("creator")
            },
            "2026-12-02T10:01:00Z"
        ),
        Err(TransitionError::Domain(WakeRefusal::NotAuthorized))
    );
}

#[test]
fn firing_emits_one_delivery_with_pre_minted_uuidv7_identities_and_the_whole_message() {
    let wake = repeating("creator");
    let (next, effects) = ok(&wake, due("10:05"), "2026-12-02T10:05:00Z");
    let [new] = created(&effects)[..] else {
        panic!("one delivery");
    };
    let message = &wake.definition.message;
    assert_eq!(new.handoff.target, message.target);
    assert_eq!(new.handoff.text, message.text);
    assert_eq!(new.handoff.delivery, message.delivery);
    assert_eq!(new.handoff.generation_guard, message.generation_guard);
    assert_eq!(new.handoff.origin.wake_id, wake.definition.wake_id);
    let ids = [
        new.handoff.origin.occurrence_id.as_str(),
        new.delivery_id.as_str(),
        new.handoff.message_id.as_str(),
    ];
    assert_eq!(
        ids,
        [
            "01890f2e-7b4c-7cc0-98c4-000000000501",
            "01890f2e-7b4c-7cc0-98c4-000000000502",
            "01890f2e-7b4c-7cc0-98c4-000000000503",
        ]
    );
    assert_eq!(next.next_due_at, Some(at("2026-12-02T10:10:00Z")));
    let first = next.first_fire.as_ref().unwrap();
    assert_eq!(first.due_at, at("2026-12-02T10:05:00Z"));
    assert!(
        effects.contains(&WakeEffect::NotifyWaiters(WaitOutcome::Fired {
            occurrence_id: first.occurrence_id.clone(),
            due_at: first.due_at,
        }))
    );
    assert_eq!(
        WakeMachine::transition(
            &wake,
            due("10:05"),
            &mut context(at("2026-12-02T10:05:00Z"), &mut VersionFourIds)
        ),
        Err(TransitionError::Domain(WakeRefusal::InvalidIdentifier))
    );
    for (event, now) in [
        (due("10:10"), "2026-12-02T10:10:00Z"),
        (due("10:05"), "2026-12-02T10:04:59Z"),
    ] {
        assert_eq!(step(&wake, event, now), Err(TransitionError::Stale));
    }
}

#[test]
fn r6_ticks_collapse_into_a_pending_or_dispatching_delivery_while_uncertain_fires_anew() {
    for view in [DeliveryView::Undispatched, DeliveryView::Dispatching] {
        let mut wake = fired(view);
        let first = wake.delivery.clone().unwrap();
        for minute in ["10:10", "10:15"] {
            let (next, effects) = ok(&wake, due(minute), &format!("2026-12-02T{minute}:00Z"));
            assert!(
                effects.is_empty(),
                "no new occurrence and no new submission"
            );
            wake = next;
        }
        let link = wake.delivery.as_ref().unwrap();
        assert_eq!(link.delivery_id, first.delivery_id);
        assert_eq!(link.occurrence_id, first.occurrence_id);
        assert_eq!(link.covered_through_at, at("2026-12-02T10:15:00Z"));
        assert_eq!(wake.next_due_at, Some(at("2026-12-02T10:20:00Z")));
    }
    let uncertain = fired(DeliveryView::Uncertain);
    let old_delivery = delivery_id(&uncertain);
    let (next, effects) = WakeMachine::transition(
        &uncertain,
        due("10:10"),
        &mut context(at("2026-12-02T10:10:00Z"), &mut SequenceIds(0x600)),
    )
    .unwrap();
    assert_eq!(
        created(&effects).len(),
        1,
        "Uncertain frees the wake for a new delivery"
    );
    assert!(
        effects.contains(&WakeEffect::StopDelivery {
            delivery_id: old_delivery.clone(),
        }),
        "superseding an uncertain delivery marks it so a known failure discards it"
    );
    assert_ne!(delivery_id(&next), old_delivery);
    assert_eq!(
        next.delivery.as_ref().unwrap().view,
        DeliveryView::Undispatched
    );
    for view in [DeliveryView::Accepted, LEGACY_FAILURE] {
        let (_, effects) = ok(&fired(view), due("10:10"), "2026-12-02T10:10:00Z");
        assert_eq!(
            created(&effects).len(),
            1,
            "{view:?} frees the wake for a new delivery"
        );
    }
}

#[test]
fn r6_ticks_missed_by_a_late_alarm_collapse_into_the_one_delivery() {
    let (wake, effects) = ok(&repeating("creator"), due("10:05"), "2026-12-02T10:17:00Z");
    assert_eq!(created(&effects).len(), 1);
    assert_eq!(
        wake.delivery.as_ref().unwrap().covered_through_at,
        at("2026-12-02T10:15:00Z")
    );
    assert_eq!(wake.next_due_at, Some(at("2026-12-02T10:20:00Z")));
    let (last, effects) = ok(&repeating("creator"), due("10:05"), "2026-12-02T10:29:00Z");
    assert_eq!(created(&effects).len(), 1);
    assert_eq!(last.state, finished(FinishReason::Completed));
    assert_eq!(
        last.delivery.as_ref().unwrap().covered_through_at,
        at("2026-12-02T10:25:00Z")
    );
}

#[test]
fn co2_a_wake_past_its_end_finishes_on_the_time_limit_with_no_delivery() {
    let wake = fired(DeliveryView::Undispatched);
    for (event, now) in [
        (due("10:10"), "2026-12-02T10:30:00Z"),
        (WakeEvent::EndTimeReached, "2026-12-02T10:30:00Z"),
        (pause(), "2026-12-02T10:31:00Z"),
    ] {
        let (ended, effects) = ok(&wake, event, now);
        assert_eq!(ended.state, finished(FinishReason::TimeLimit));
        assert!(created(&effects).is_empty());
        assert!(effects.contains(&WakeEffect::StopDelivery {
            delivery_id: delivery_id(&wake)
        }));
        assert_eq!(WakeMachine::next_due(&ended), None);
    }
    let mut overrun = repeating("creator");
    overrun.definition.expires_at = at("2026-12-02T10:05:00Z");
    let (ended, effects) = ok(&overrun, due("10:05"), "2026-12-02T10:05:00Z");
    assert_eq!(ended.state, finished(FinishReason::TimeLimit));
    assert_eq!(
        effects,
        [WakeEffect::NotifyWaiters(
            WaitOutcome::TimeLimitWithoutFiring
        )]
    );
}

#[test]
fn r7_a_one_shot_finishes_completed_and_its_pending_delivery_continues() {
    let (wake, effects) = ok(&one_shot_at("10:05"), due("10:05"), "2026-12-02T10:05:00Z");
    assert_eq!(wake.state, finished(FinishReason::Completed));
    assert_eq!(wake.next_due_at, None);
    assert_eq!(created(&effects).len(), 1);
    assert!(!effects.contains(&WakeEffect::StopDelivery {
        delivery_id: delivery_id(&wake)
    }));
    assert_eq!(
        wake.delivery.as_ref().unwrap().view,
        DeliveryView::Undispatched
    );
    let (accepted, _) = ok(
        &wake,
        WakeEvent::DeliveryChanged {
            delivery_id: delivery_id(&wake),
            view: DeliveryView::Accepted,
        },
        "2026-12-02T10:06:00Z",
    );
    assert_eq!(
        accepted.delivery.as_ref().unwrap().view,
        DeliveryView::Accepted
    );
    assert_eq!(
        step(
            &wake,
            WakeEvent::DeliveryChanged {
                delivery_id: "01890f2e-7b4c-7cc0-98c4-0000000000f1"
                    .to_owned()
                    .try_into()
                    .unwrap(),
                view: DeliveryView::Accepted,
            },
            "2026-12-02T10:06:00Z"
        ),
        Err(TransitionError::Stale)
    );
}
