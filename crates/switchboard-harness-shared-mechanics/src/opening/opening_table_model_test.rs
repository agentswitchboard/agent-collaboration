use super::tests::{create_attempt, create_request, enqueue_restore, owner, restore_request};
use super::*;
use crate::opening::{
    OpeningEvent as E, OpeningPhase as P, OpeningPolicy, RestoreMilestone,
    opening_test_adapter::{OrderWitness, TestOpenedSession, TestOpening, TestRestoreSignal},
};
use crate::run_ledger::ReadmitOutcome;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use state_machine_core::StateMachine;
use switchboard_harness_contracts::{
    AcceptedRunSettings, CloseAttempt, CloseFact, HeldOpeningKind, OwnerSetting,
    ProviderSettingKind, RestoreVia, RunAttempt, SettingApplication, SettingAttempt,
    SettingValueId, WriterState,
};
type Table = OpeningTable<TestOpening>;
type Input = Command<TestOpening>;
type Output = Effect<TestOpening>;

#[test]
fn opening_table_agrees_with_policy_and_independent_model() {
    let mut reach = ReachTracker::new(&[
        "create_begin",
        "create_writer_accepted",
        "create_writer_refused",
        "create_provider_created",
        "create_configure_and_configured",
        "create_activate_rekey_to_run",
        "create_reader_accepted_active",
        "restore_begin_unbound",
        "restore_begin_bound",
        "restore_wrong_session_refused",
        "restore_load_replay_held",
        "restore_resume_held",
        "restore_accept_settings_prepared",
        "restore_activate_active",
        "close_asked_from_restore",
        "close_asked_from_active",
        "close_deferred_restore",
        "close_confirmed",
        "close_refused_live",
        "readmit_reopened",
        "readmit_marker_absent_live",
        "readmit_marker_absent_route_removed",
        "readmit_different_marker",
        "readmit_route_lost",
    ]);
    hegel::Hegel::new(|case| run_history(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    eprintln!("opening history reach: {reach:?}");
    reach.assert_all_reached();
}

#[test]
fn opening_table_fences_every_retired_row_before_returning() {
    let mut reach = ReachTracker::new(&[
        "fence_withdraws_untaken_create_offer",
        "fence_withdraws_untaken_restore_offer",
        "fence_marks_route_removed_on_retire",
        "fence_withdraws_held_setter_claims",
        "fence_on_stop_all",
    ]);
    hegel::Hegel::new(|case| run_fences(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    eprintln!("opening fences reach: {reach:?}");
    reach.assert_all_reached();
}

#[test]
fn opening_table_port_refusal_is_sticky_and_stale_instances_never_mutate() {
    let mut reach = ReachTracker::new(&[
        "stale_instance_rejected",
        "removed_routes_collected",
        "stop_all_writer_stopped",
        "stop_all_connection_retired",
        "stop_all_sticky_noop",
        "refused_after_port_stop",
    ]);
    hegel::Hegel::new(|case| run_stops(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    eprintln!("opening stops reach: {reach:?}");
    reach.assert_all_reached();
}

fn session() -> TestOpenedSession {
    TestOpenedSession::ordered(OrderWitness::default(), "session dropped")
}
fn generation(case: &hegel::TestCase) -> SessionGeneration {
    SessionGeneration::from_number(case.draw(gs::integers::<u64>().min_value(1).max_value(2)))
}
fn setter(generation: SessionGeneration) -> Input {
    Command::PutSettingBack {
        attempt: Box::new(SettingAttempt {
            restore: restore_request(generation).run,
            setting: OwnerSetting {
                change: RunAttempt {
                    generation,
                    attempt: SettingApplication(create_attempt(51).0),
                },
                kind: ProviderSettingKind::Mode,
            },
            value: SettingValueId("ask".into()),
            catalogue: Default::default(),
        }),
        session: "bound-session".into(),
    }
}
fn refused<T>(result: Result<T, Rejected<TestOpening>>) -> LifecycleRefusal {
    result.err().expect("command must be rejected").reason
}

#[path = "opening_history_test.rs"]
mod history;
use history::run_history;

fn run_fences(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let mut table = Table::default();
    let run = generation(case);
    let create = create_attempt(case.draw(gs::integers::<u16>()));
    let (instance, Effect::OfferCreate(start)) = table
        .begin_create(false, create, create_request())
        .ok()
        .unwrap()
    else {
        panic!("create")
    };
    let released = table
        .apply(Slot::Create(create), &instance, Command::Retire)
        .ok()
        .unwrap();
    assert!(!released.faulted() && !start.offer.take());
    reach.mark("fence_withdraws_untaken_create_offer");
    let (instance, Effect::OfferRestore(start)) = table
        .begin_restore(
            None,
            owner(),
            restore_request(run),
            CancellationToken::new(),
        )
        .ok()
        .unwrap()
    else {
        panic!("restore")
    };
    let slot = Slot::Run(run);
    let released = table.apply(slot, &instance, Command::Retire).ok().unwrap();
    assert!(!released.faulted() && !start.offer.take());
    assert!(start.resources.route.is_removed());
    reach.mark("fence_withdraws_untaken_restore_offer");
    reach.mark("fence_marks_route_removed_on_retire");
    let (instance, route) = enqueue_restore(&mut table, run);
    let held = RestoreMilestone::held(session(), None, None, false);
    assert!(matches!(
        table.apply(slot, &instance, Command::RestoreProgress(held, None)),
        Ok(Effect::None)
    ));
    let claims: Vec<_> = (0..case.draw(gs::integers::<u8>().min_value(1).max_value(5)))
        .map(|_| {
            let Ok(Effect::ReserveSetter(claim)) = table.apply(slot, &instance, setter(run)) else {
                panic!("reserve setter")
            };
            claim
        })
        .collect();
    let stopped = case.draw(gs::booleans());
    let effects = if stopped {
        table.stop_all(LifecycleRefusal::ConnectionRetired).unwrap()
    } else {
        let command = if case.draw(gs::booleans()) {
            Command::Retire
        } else {
            Command::RouteRemoved(route.clone())
        };
        vec![table.apply(slot, &instance, command)]
    };
    assert_eq!(effects.len(), 1);
    assert!(effects[0].as_ref().is_ok_and(|effect| !effect.faulted()));
    assert!(route.is_removed());
    assert!(claims.iter().all(|claim| !claim.take()));
    reach.mark("fence_withdraws_held_setter_claims");
    if stopped {
        reach.mark("fence_on_stop_all");
    }
}

fn run_stops(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let mut table = Table::default();
    let run = generation(case);
    let slot = Slot::Run(run);
    let (stale, _) = enqueue_restore(&mut table, run);
    assert!(matches!(
        table.apply(slot, &stale, Command::Retire),
        Ok(Effect::Release(_))
    ));
    let (current, route) = enqueue_restore(&mut table, run);
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(8)) {
        let command = match case.draw(gs::integers::<u8>().max_value(2)) {
            0 => Command::WriterStopped,
            1 => Command::Retire,
            _ => Command::RouteRemoved(route.clone()),
        };
        assert_eq!(
            refused(table.apply(slot, &stale, command)),
            LifecycleRefusal::AttemptMismatch
        );
        assert_eq!(
            table.exact(slot, &current).unwrap().phase(),
            P::AwaitingRestore
        );
        assert!(!route.is_removed());
        reach.mark("stale_instance_rejected");
    }
    route.mark_removed();
    let (removed, refusal) = table.removed_routes();
    assert_eq!(refusal, None);
    assert_eq!(removed.len(), 1);
    assert!(
        removed[0].0 == slot
            && removed[0].1.is_same_as(&current)
            && removed[0].2.is_same_as(&route)
    );
    reach.mark("removed_routes_collected");
    let stopped = LifecycleRefusal::Writer(WriterState::Stopped);
    let retired = LifecycleRefusal::ConnectionRetired;
    let mut expected = None;
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(12)) {
        let reason = if case.draw(gs::booleans()) {
            stopped
        } else {
            retired
        };
        let result = table.stop_all(reason);
        let prior = expected;
        if prior != Some(retired) {
            expected = Some(reason);
        }
        assert_eq!(table.port_refusal(), expected);
        if prior == expected {
            assert!(result.is_none());
            reach.mark("stop_all_sticky_noop");
        } else {
            assert!(
                result
                    .unwrap()
                    .iter()
                    .all(|r| r.as_ref().is_ok_and(|e| !e.faulted()))
            );
            reach.mark(if reason == stopped {
                "stop_all_writer_stopped"
            } else {
                "stop_all_connection_retired"
            });
        }
        let refusal = expected.unwrap();
        assert_eq!(
            refused(table.begin_create(false, create_attempt(5), create_request())),
            refusal
        );
        let request = restore_request(run);
        let setup = ActivationSetup::Restored(request.run);
        assert_eq!(
            refused(table.begin_restore(None, owner(), request, CancellationToken::new())),
            refusal
        );
        assert_eq!(table.close_target(run, true).err(), Some(refusal));
        assert_eq!(
            table
                .begin_reader(true, owner(), setup, &CancellationToken::new())
                .err(),
            Some(if refusal == stopped {
                ActivationRefusal::WriterStopped
            } else {
                ActivationRefusal::ConnectionRetired
            })
        );
        reach.mark("refused_after_port_stop");
    }
}
