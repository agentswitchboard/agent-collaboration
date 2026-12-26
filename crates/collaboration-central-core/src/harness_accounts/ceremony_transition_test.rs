use super::{Change, State, transition};
use central_engine_test_support::reach::ReachTracker;
use central_link_protocol::person_link_rpc::OnboardingChallengeWire;

const STARTS: [(State, &str); 9] = [
    (State::PendingChallenge, "from pending"),
    (State::ChallengeReady, "from ready"),
    (State::EnvelopeRelayed, "from relayed"),
    (State::Completed, "from completed"),
    (State::Cancelled, "from cancelled"),
    (State::Expired, "from expired"),
    (State::Failed, "from failed"),
    (State::MacOffline, "from offline"),
    (State::UnknownOutcome, "from unknown"),
];
const FOLLOWERS: [&str; 8] = [
    "ready after completed",
    "relay after completed",
    "complete after completed",
    "fail after completed",
    "cancel after completed",
    "expire after completed",
    "offline after completed",
    "unknown after completed",
];

fn change(number: usize) -> Change {
    match number {
        // The transition does not look into the challenge.
        0 => Change::Ready(Box::new(OnboardingChallengeWire::LocalCliInstruction {
            command_hint: "fixture".into(),
        })),
        1 => Change::Relay,
        2 => Change::Complete,
        3 => Change::Fail("begin_refused".into()),
        4 => Change::Cancel,
        5 => Change::Expire,
        6 => Change::Offline,
        _ => Change::Unknown,
    }
}

#[test]
fn completed_survives_every_following_report_cancel_deadline_and_restart() {
    use hegel::generators as gs;
    let labels: Vec<_> = STARTS
        .iter()
        .map(|(_, label)| *label)
        .chain(FOLLOWERS)
        .chain(["pending became ready", "ready became relayed"])
        .collect();
    let mut reached = ReachTracker::new(&labels);
    hegel::Hegel::new(|case| {
        // A third of the histories begin with the normal path, which free steps seldom take.
        let normal = case.draw(gs::integers::<u8>().max_value(2)) == 0;
        let last_start = if normal { 1 } else { STARTS.len() - 1 };
        let start = case.draw(gs::integers::<usize>().max_value(last_start));
        let first: &[usize] = match (normal, start) {
            (true, 0) => &[0, 1],
            (true, _) => &[1],
            (false, _) => &[],
        };
        let (mut state, from) = STARTS[start];
        let complete_at = first.len() + case.draw(gs::integers::<usize>().max_value(15));
        for n in 0..32 {
            let number = if let Some(step) = first.get(n) {
                *step
            } else if n == complete_at {
                2
            } else {
                case.draw(gs::integers::<usize>().max_value(FOLLOWERS.len() - 1))
            };
            let previous = state;
            state = transition(state, &change(number), None).unwrap_or(state);
            if previous == State::Completed || n >= complete_at {
                assert_eq!(state, State::Completed);
            }
            if previous == State::Completed {
                reached.mark(FOLLOWERS[number]);
            }
            match (previous, state) {
                (State::PendingChallenge, State::ChallengeReady) => {
                    reached.mark("pending became ready");
                }
                (State::ChallengeReady, State::EnvelopeRelayed) => {
                    reached.mark("ready became relayed");
                }
                _ => {}
            }
        }
        reached.mark(from);
    })
    .settings(hegel::Settings::new().test_cases(900))
    .run();
    eprintln!("{reached:?}");
    reached.assert_all_reached();
}
