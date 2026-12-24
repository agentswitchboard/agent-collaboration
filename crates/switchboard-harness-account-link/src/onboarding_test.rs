use super::*;
use hegel::generators as gs;
use state_machine_core::StateTag;

#[expect(clippy::expect_used, reason = "the fixture begins in a live ceremony")]
fn active() -> Running {
    let mut entry = Running {
        id: CeremonyId::new_v7(1, [1; 10]),
        expires: 100,
        stop: CancellationToken::new(),
        state: State::Idle,
        input: None,
    };
    entry
        .advance(Action::Start { expires_at_ms: 100 }, 1)
        .expect("begin");
    entry
}

#[test]
fn cancellation_and_expiry_cannot_spend_an_admitted_save() {
    for after in [Action::Saved, Action::Fail] {
        let mut entry = active();
        entry.advance(Action::Submit, 2).expect("submit");
        entry.advance(Action::Verified, 3).expect("admit save");
        for at in [4, 100, 101] {
            entry.stop(at);
            assert!(!entry.stop.is_cancelled());
            assert!(matches!(entry.state, State::Saving { .. }));
        }
        entry.advance(after, 102).expect("finish past expiry");
        assert_eq!(
            entry.state,
            if after == Action::Saved {
                State::Completed
            } else {
                State::Failed
            }
        );
    }
}

#[test]
fn generated_stops_do_not_race_a_committed_profile_into_discard() {
    let mut reached = std::collections::BTreeSet::new();
    hegel::Hegel::new(|case| {
        let mut entry = active();
        let mut admitted = false;
        for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(20)) {
            let op = case.draw(gs::integers::<u8>().max_value(7));
            if entry.state.is_terminal() {
                break;
            }
            match op {
                0 => {
                    let _ = entry.advance(Action::Submit, 2);
                }
                1 => {
                    admitted |= entry.advance(Action::Verified, 3).is_ok();
                }
                2 => {
                    let _ = entry.advance(Action::Saved, 4);
                }
                3 | 4 => entry.stop(5),
                5 => entry.stop(101),
                6 => {
                    let _ = entry.advance(Action::Fail, 6);
                }
                _ => {} // Losing a link leaves the ceremony live.
            }
            if admitted {
                assert!(!entry.stop.is_cancelled());
            }
        }
        if !entry.state.is_terminal() {
            if admitted {
                assert!(entry.advance(Action::Saved, 102).is_ok());
            } else {
                entry.stop(101);
            }
        }
        assert!(entry.state.is_terminal());
        assert!(!entry.stop.is_cancelled() || entry.state != State::Completed);
        reached.insert(entry.state.state_tag());
    })
    .settings(hegel::Settings::new().test_cases(1500))
    .run();
    for state in ["completed", "failed", "expired", "cancelled"] {
        assert!(reached.contains(state), "{state}");
    }
}

#[test]
fn not_ready_only_confirms_a_challenge_after_a_lost_answer() {
    use ReportMachineOnboardingChallengeReply::{Accepted, Refused};
    let not_ready = Refused {
        reason: ReportMachineOnboardingChallengeRefusal::CeremonyNotReady {},
    };
    assert!(!challenge_delivered(Some((not_ready.clone(), false))));
    assert!(challenge_delivered(Some((not_ready, true))));
    assert!(challenge_delivered(Some((Accepted {}, false))));
    assert!(!challenge_delivered(None));
    assert!(!challenge_delivered(Some((
        Refused {
            reason: ReportMachineOnboardingChallengeRefusal::InvalidChallenge {}
        },
        true
    ))));
}
