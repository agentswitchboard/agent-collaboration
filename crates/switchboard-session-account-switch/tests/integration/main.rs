//! A second request or an out-of-order callback cannot discharge an active switch.
use hegel::generators as gs;
use switchboard_session_account_switch::{
    journal::MoveJournal,
    machine::{
        ManualAccountSwitchMachine as Machine, Route, SwitchEffect as Effect, SwitchEvent as Event,
        SwitchRequest, SwitchState as State, TurnActivity,
    },
};
use switchboard_session_payloads::session_account::{
    AccountSwitchRefusalCode as Code, AccountSwitchTiming as Timing,
    AccountSwitchWarning as Warning, SessionAccountSwitchOutcome as Outcome,
};

#[expect(
    clippy::expect_used,
    reason = "Invalid generated fixture IDs must fail at construction."
)]
fn request(from: &str, to: &str, number: u16) -> SwitchRequest {
    SwitchRequest {
        request_id: format!("01890f2e-7b4c-7cc0-98c4-00000000{number:04x}")
            .parse()
            .expect("fixture request"),
        switch_id: format!("01890f2e-7b4c-7cc0-98c4-10000000{number:04x}")
            .parse()
            .expect("fixture operation"),
        route: Route::Antigravity { from: from.into() },
        to: to.into(),
        to_label: to.into(),
        warnings: vec![Warning::AccountInCooldown { until_ms: Some(42) }],
        timing: Timing::AtTurnEnd,
    }
}

fn start(request: SwitchRequest) -> Event {
    Event::SwitchRequested {
        request,
        turn: TurnActivity::Idle,
        driver_authorized: true,
    }
}

#[hegel::test(test_cases = 120)]
fn arbitrary_hops_require_verification_before_move_and_exactly_one_terminal_receipt(
    case: hegel::TestCase,
) {
    let mut from = "a";
    for number in 1..=8 {
        let to = case.draw(gs::sampled_from(&["a", "b", "c"]));
        if from == to {
            continue;
        }
        let pick = request(from, to, number);
        let (mut state, _) = Machine::transition(State::Idle, start(pick.clone()));
        let collision = case.draw(gs::sampled_from(&[true, false]));
        let mut events = vec![Event::SourceQuiesced];
        if collision {
            events.push(Event::PreflightChecked(Err(Code::TargetCollision)));
        } else {
            events.extend([
                Event::PreflightChecked(Ok(())),
                Event::BackupFinished(Ok(("backup".into(), MoveJournal::default()))),
                Event::FilesMoved(MoveJournal::default()),
                Event::PinAndPoolCommitted,
                Event::TargetLoaded,
            ]);
        }
        let mut moves = 0;
        let mut commits = 0;
        for event in events {
            let other = request(from, "other", number + 10);
            let (unchanged, denied) = Machine::transition(state.clone(), start(other));
            assert_eq!(unchanged, state);
            assert!(matches!(
                denied.as_slice(),
                [Effect::SaveReceipt(
                    _,
                    Outcome::Refused {
                        code: Code::SwitchAlreadyInProgress
                    }
                )]
            ));
            let (unchanged, replay) = Machine::transition(state.clone(), start(pick.clone()));
            assert_eq!(unchanged, state);
            assert!(
                matches!(replay.as_slice(),[Effect::Reply(Outcome::Accepted{switch_id,..})] if switch_id==pick.switch_id.as_str())
            );
            let verified = matches!(event, Event::BackupFinished(Ok(_)));
            let (next, effects) = Machine::transition(state, event);
            for effect in effects {
                match effect {
                    Effect::ExecuteJournaledSingleChatMove => {
                        assert!(verified);
                        moves += 1;
                    }
                    Effect::AtomicCommitReceiptAndClearSwitch(id, outcome) => {
                        commits += 1;
                        assert_eq!(id, pick.request_id);
                        if collision {
                            assert_eq!(
                                outcome,
                                Outcome::Refused {
                                    code: Code::TargetCollision
                                }
                            );
                        } else {
                            assert!(
                                matches!(outcome,Outcome::Switched{to_profile_id,warnings,..} if to_profile_id==to && warnings==pick.warnings)
                            );
                        }
                    }
                    Effect::ReleaseHeldPromptsAndRescanWakes => assert_eq!(commits, 1),
                    _ => {}
                }
            }
            state = next;
        }
        assert_eq!(commits, 1);
        assert_eq!(moves, if collision { 0 } else { 1 });
        assert_eq!(state, State::Idle);
        if !collision {
            from = to;
        }
    }
}

#[hegel::test(test_cases = 100)]
fn pending_request_conflicts_never_execute_and_replacement_settles_the_old_id(
    case: hegel::TestCase,
) {
    let original = request("a", "b", 1);
    let (pending, _) = Machine::transition(
        State::Idle,
        Event::SwitchRequested {
            request: original.clone(),
            turn: TurnActivity::Active,
            driver_authorized: true,
        },
    );
    let mut other = original.clone();
    if case.draw(gs::sampled_from(&[true, false])) {
        other.to = "c".into();
    } else {
        other.timing = Timing::CancelActiveTurnAndContinue;
    }
    let (same, effects) = Machine::transition(pending.clone(), start(other));
    assert_eq!(pending, same);
    assert_eq!(
        effects,
        [Effect::Reply(Outcome::Refused {
            code: Code::RequestIdConflict
        })]
    );
    let mut replacement = request("a", "c", 2);
    replacement.timing = Timing::CancelActiveTurnAndContinue;
    let (next, effects) = Machine::transition(pending, start(replacement));
    assert!(matches!(next, State::QuiescingSource(_)));
    assert!(
        matches!(effects.first(),Some(Effect::SaveReceipt(id,Outcome::Refused{code:Code::SupersededByNewSwitch})) if *id==original.request_id)
    );
    assert_eq!(effects.last(), Some(&Effect::CancelAndCloseSourceChat));
}
