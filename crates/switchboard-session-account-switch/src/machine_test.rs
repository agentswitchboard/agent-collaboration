use super::*;
use ManualAccountSwitchMachine as Machine;
use hegel::generators as gs;

fn request(route: Route) -> SwitchRequest {
    SwitchRequest {
        request_id: "01890f2e-7b4c-7cc0-98c4-000000000001"
            .parse()
            .expect("request id"),
        switch_id: "01890f2e-7b4c-7cc0-98c4-000000000002"
            .parse()
            .expect("switch id"),
        route,
        to: "b".into(),
        to_label: "Second".into(),
        warnings: vec![AccountSwitchWarning::QuotaReadingStale],
        timing: Timing::AtTurnEnd,
    }
}

fn start(route: Route) -> Event {
    Event::SwitchRequested {
        request: request(route),
        turn: TurnActivity::Active,
        driver_authorized: true,
    }
}

fn agy() -> Route {
    Route::Antigravity { from: "a".into() }
}

#[hegel::test(test_cases = 100)]
fn restart_before_verified_move_never_rolls_back_and_after_move_never_releases_early(
    case: hegel::TestCase,
) {
    let mut state = State::Idle;
    let events = [
        start(agy()),
        Event::TurnEnded {
            driver_still_authorized: true,
        },
        Event::SourceQuiesced,
        Event::PreflightChecked(Ok(())),
        Event::BackupFinished(Ok(("backup".into(), MoveJournal::default()))),
        Event::FilesMoved(MoveJournal::default()),
        Event::PinAndPoolCommitted,
        Event::TargetLoadFailed("load failed".into()),
        Event::TargetQuiesced,
        Event::RollbackIoFailed("retry".into()),
    ];
    for (index, event) in events.into_iter().enumerate() {
        state = Machine::transition(state, event).0;
        assert!(state.active().is_some());
        let saved = serde_json::to_vec(&state).expect("encode");
        let restored = serde_json::from_slice(&saved).expect("decode");
        assert_eq!(state, restored);
        let (mut next, effects) = Machine::transition(restored, Event::RouterRestarted);
        if index < 4 {
            assert_eq!(next, State::Idle);
            assert!(matches!(
                effects.first(),
                Some(Effect::AtomicCommitReceiptAndClearSwitch(
                    _,
                    Outcome::Refused {
                        code: Code::InterruptedByRestart
                    }
                ))
            ));
            continue;
        }
        assert!(matches!(next, State::QuiescingTargetForRollback(_)));
        assert!(!effects.contains(&Effect::ReleaseHeldPromptsAndRescanWakes));
        for _ in 0..case.draw(gs::integers::<u8>()) % 5 {
            let (waiting, effects) = Machine::transition(next, Event::TargetQuiesceTimedOut);
            assert!(matches!(waiting, State::RollbackPending { .. }));
            assert_eq!(effects.last(), Some(&Effect::ScheduleRollbackRetry));
            let retry = case.draw(gs::sampled_from(&[
                Event::RollbackRetryTriggered,
                Event::RouterRestarted,
                start(agy()),
            ]));
            next = Machine::transition(waiting, retry).0;
        }
        let (rolling, actions) = Machine::transition(next, Event::TargetQuiesced);
        assert_eq!(actions.last(), Some(&Effect::ExecuteJournaledRollback));
        let (done, actions) = Machine::transition(rolling, Event::RollbackFinished);
        assert_eq!(done, State::Idle);
        assert!(
            matches!(actions.first(),Some(Effect::AtomicCommitReceiptAndClearSwitch(_,Outcome::RolledBack {restored_profile_id,..})) if restored_profile_id=="a")
        );
        assert_eq!(
            actions.last(),
            Some(&Effect::ReleaseHeldPromptsAndRescanWakes)
        );
    }
}

#[test]
fn restart_of_proxy_rebind_inspects_the_pin_without_repeating_the_write() {
    let (pending, _) = Machine::transition(State::Idle, start(Route::Proxy { from: None }));
    let (state, _) = Machine::transition(
        pending,
        Event::TurnEnded {
            driver_still_authorized: true,
        },
    );
    let (recovered, effects) = Machine::transition(state.clone(), Event::RouterRestarted);
    assert_eq!(recovered, state);
    assert_eq!(effects, [Effect::InspectProxyPinForRestartRecovery]);
    let (_, actions) = Machine::transition(state, Event::AffinityRebound);
    assert!(
        matches!(actions.first(),Some(Effect::AtomicCommitReceiptAndClearSwitch(_,Outcome::Switched {warnings,..})) if warnings==&[AccountSwitchWarning::QuotaReadingStale])
    );
}

#[hegel::test(test_cases = 80)]
fn pending_never_moves_on_stall_revocation_or_out_of_order_success(case: hegel::TestCase) {
    let (mut state, _) = Machine::transition(State::Idle, start(agy()));
    for _ in 0..case.draw(gs::integers::<u8>()) % 12 {
        let illegal = case.draw(gs::sampled_from(&[
            Event::TargetLoaded,
            Event::PinAndPoolCommitted,
            Event::SourceQuiesced,
            Event::RollbackFinished,
            Event::AffinityRebound,
        ]));
        let (next, effects) = Machine::transition(state.clone(), illegal);
        assert_eq!(state, next);
        assert!(effects.is_empty());
        state = next;
    }
    let event = case.draw(gs::sampled_from(&[
        Event::TurnStalledWhilePending,
        Event::TurnEnded {
            driver_still_authorized: false,
        },
    ]));
    let (next, effects) = Machine::transition(state, event);
    assert_eq!(next, State::Idle);
    assert!(matches!(
        effects.first(),
        Some(Effect::AtomicCommitReceiptAndClearSwitch(
            _,
            Outcome::Refused { .. }
        ))
    ));
    assert!(!effects.contains(&Effect::CancelAndCloseSourceChat));
}

#[hegel::test(test_cases = 100)]
fn arbitrary_events_never_release_an_active_switch(case: hegel::TestCase) {
    let mut state = State::Idle;
    for _ in 0..case.draw(gs::integers::<u8>().min_value(2).max_value(48)) {
        let event = case.draw(gs::sampled_from(&[
            start(agy()),
            start(Route::Proxy { from: None }),
            Event::TurnEnded {
                driver_still_authorized: true,
            },
            Event::TurnEnded {
                driver_still_authorized: false,
            },
            Event::TurnStalledWhilePending,
            Event::RouterRestarted,
            Event::AffinityRebound,
            Event::AffinityRebindFailed(Code::AffinityRebindFailed),
            Event::SourceQuiesced,
            Event::SourceQuiesceTimedOut,
            Event::PreflightChecked(Ok(())),
            Event::PreflightChecked(Err(Code::TargetCollision)),
            Event::BackupFinished(Ok(("backup".into(), MoveJournal::default()))),
            Event::BackupFinished(Err(Code::BackupFailed)),
            Event::FilesMoved(MoveJournal::default()),
            Event::MoveFailed {
                reason: "failure".into(),
                partial_journal: MoveJournal::default(),
            },
            Event::PinAndPoolCommitted,
            Event::PinCommitFailed("pin".into()),
            Event::TargetLoaded,
            Event::TargetLoadFailed("load".into()),
            Event::TargetQuiesced,
            Event::TargetQuiesceTimedOut,
            Event::RollbackFinished,
            Event::RollbackIoFailed("retry".into()),
            Event::RollbackRetryTriggered,
        ]));
        let (next, effects) = Machine::transition(state, event);
        if effects.contains(&Effect::ReleaseHeldPromptsAndRescanWakes) {
            assert_eq!(next, State::Idle);
            assert!(matches!(
                effects.first(),
                Some(Effect::AtomicCommitReceiptAndClearSwitch(..))
            ));
        }
        state = next;
    }
}
