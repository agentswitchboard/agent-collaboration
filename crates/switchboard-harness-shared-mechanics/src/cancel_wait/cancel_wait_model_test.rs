use super::tests::{key, reservation};
use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;

const LABELS: [&str; 10] = [
    "begin_absent_to_pending",
    "begin_pending_replace",
    "begin_refused_full",
    "begin_refused_stopped",
    "take_pending_drained",
    "take_pending_expired_with_responses",
    "take_absent_drained",
    "take_absent_expired_empty",
    "discard_pending",
    "discard_absent",
];

struct FakePendingDrain(Vec<PendingTurnResponse>);

fn run_case(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let keys = [key(1), key(2), key(3)];
    let mut model = BTreeMap::<DispatchAuthorization, Vec<PendingTurnResponse>>::new();
    let mut table = CancelWaitTable::<FakePendingDrain>::new();
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(50)) {
        let auth = &keys[case.draw(gs::integers::<usize>().max_value(2))];
        let step = case.draw(gs::integers::<u8>().max_value(7));
        let label = match step {
            0..=4 => {
                let responses: Vec<_> = (0..case.draw(gs::integers::<u8>().max_value(8)))
                    .map(|_| PendingTurnResponse {
                        method: if case.draw(gs::booleans()) {
                            "permission"
                        } else {
                            "form"
                        },
                        request_id: case.draw(gs::integers::<u64>()).to_string(),
                    })
                    .collect();
                let (reserved, rx) = reservation();
                let mut admission = Some(match step {
                    3 => ReplyAdmission::Refused(WriterState::Full),
                    4 => ReplyAdmission::Refused(WriterState::Stopped),
                    _ => reserved,
                });
                let result = table.begin(
                    auth.clone(),
                    FakePendingDrain(responses.clone()),
                    &mut || admission.take().unwrap(),
                );
                assert!(admission.is_none());
                match (step, result) {
                    (3, CancelWaitBegin::Refused(CancelReservationRefusal::Full)) => {
                        "begin_refused_full"
                    }
                    (4, CancelWaitBegin::Refused(CancelReservationRefusal::Stopped)) => {
                        "begin_refused_stopped"
                    }
                    (0..=2, CancelWaitBegin::Waiting { completion, drain }) => {
                        assert_eq!(drain.0, responses);
                        completion.send(WorkReply::ConnectionLost);
                        assert_eq!(rx.try_recv(), Ok(WorkReply::ConnectionLost));
                        if model.insert(auth.clone(), responses).is_some() {
                            "begin_pending_replace"
                        } else {
                            "begin_absent_to_pending"
                        }
                    }
                    _ => panic!("reservation result disagrees with step {step}"),
                }
            }
            5 | 6 => {
                let expired = step == 6;
                let previous = model.remove(auth);
                let mut read = false;
                let report = table.take_report(
                    auth,
                    if expired {
                        CancelDrainWait::Expired
                    } else {
                        CancelDrainWait::Drained
                    },
                    |drain| {
                        read = true;
                        drain.0.clone()
                    },
                );
                assert_eq!(read, expired && previous.is_some());
                assert_eq!(
                    report,
                    if expired {
                        CancelDrainReport::Expired {
                            pending: previous.clone().unwrap_or_default(),
                        }
                    } else {
                        CancelDrainReport::Drained
                    }
                );
                match (expired, previous) {
                    (false, None) => "take_absent_drained",
                    (false, Some(_)) => "take_pending_drained",
                    (true, None) => "take_absent_expired_empty",
                    (true, Some(rows)) if !rows.is_empty() => "take_pending_expired_with_responses",
                    (true, Some(_)) => "",
                }
            }
            _ => {
                let present = model.remove(auth).is_some();
                assert_eq!(table.discard(auth), present);
                if present {
                    "discard_pending"
                } else {
                    "discard_absent"
                }
            }
        };
        for candidate in &keys {
            assert_eq!(
                table.state_of(candidate),
                if model.contains_key(candidate) {
                    CancelWaitState::Pending
                } else {
                    CancelWaitState::Absent
                }
            );
            assert_eq!(
                table.pending.get(candidate).map(|drain| &drain.0),
                model.get(candidate)
            );
        }
        if !label.is_empty() {
            reach.mark(label);
        }
    }
}

#[test]
fn cancel_wait_matches_exact_pending_responses() {
    let mut reach = ReachTracker::new(&LABELS);
    hegel::Hegel::new(|case| run_case(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    eprintln!("cancel_wait reach: {reach:?}");
    reach.assert_all_reached();
}
