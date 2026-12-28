use super::*;
use hegel::{Hegel, Settings, TestCase, generators as gs};
use std::collections::BTreeMap;
use workspace_model::central_mail::MessageRefusal;

/// How often each required behavior was seen. This crate's layer policy admits
/// no workspace test helper that could count them for it.
struct Reached(BTreeMap<&'static str, usize>);

impl Reached {
    fn new(required: &[&'static str]) -> Self {
        Self(required.iter().map(|&label| (label, 0)).collect())
    }

    fn mark(&mut self, label: &'static str) {
        *self.0.get_mut(label).expect("a required label") += 1;
    }

    fn assert_all_reached(&self) {
        assert!(self.0.values().all(|&count| count > 0), "{:?}", self.0);
    }
}

fn at(second: i64) -> Timestamp {
    Timestamp::from_timestamp(second, 0).unwrap()
}

fn draw_outcome(case: &TestCase) -> MessageOutcome {
    let second = case.draw(gs::integers::<i64>().min_value(0).max_value(3));
    match case.draw(gs::integers::<u8>().max_value(5)) {
        0 => MessageOutcome::StillWaiting {
            arrived_at: None,
            cutoff: at(second),
        },
        1 => MessageOutcome::StillWaiting {
            arrived_at: Some(at(second)),
            cutoff: at(9),
        },
        2 => MessageOutcome::DeliveryNotConfirmed,
        3 => MessageOutcome::DeliveredSeenNotConfirmed {
            arrived_at: at(second),
        },
        4 => MessageOutcome::Refused {
            reason: MessageRefusal::UnknownSession,
        },
        _ => MessageOutcome::Refused {
            reason: MessageRefusal::CannotSteer,
        },
    }
}

fn stored(outcome: MessageOutcome) -> StoredSenderOutcome {
    StoredSenderOutcome {
        inbox_message_id: "01890f2e-7b4c-7cc0-98c4-000000000001".parse().unwrap(),
        message_id: "01890f2e-7b4c-7cc0-98c4-000000000002".parse().unwrap(),
        request_id: "01890f2e-7b4c-7cc0-98c4-000000000003".parse().unwrap(),
        outcome,
        reported_at: at(0),
    }
}

/// What a sender may be left with after hearing `heard` in this order: a refusal
/// once there is one, otherwise the ending that says most, otherwise the wait.
fn expected_after(heard: &[MessageOutcome]) -> Option<MessageOutcome> {
    use MessageOutcome as Outcome;
    let first = |wanted: fn(&Outcome) -> bool| heard.iter().copied().find(wanted);
    first(|outcome| matches!(outcome, Outcome::Refused { .. }))
        .or_else(|| first(|outcome| matches!(outcome, Outcome::DeliveredSeenNotConfirmed { .. })))
        .or_else(|| first(|outcome| matches!(outcome, Outcome::DeliveryNotConfirmed)))
        .or_else(|| first(|outcome| matches!(outcome, Outcome::StillWaiting { .. })))
}

#[test]
fn outcomes_in_any_order_leave_the_sender_with_the_strongest_one() {
    let mut reach = Reached::new(&[
        "an ending replaced the wait",
        "a refusal replaced the wait",
        "a late wait never replaced an ending",
        "a second wait changed nothing",
        "a stronger ending replaced a weaker one",
        "two refusals contradict",
    ]);
    Hegel::new(|case| one_history(&case, &mut reach))
        .settings(Settings::new().test_cases(300))
        .run();
    reach.assert_all_reached();
}

fn one_history(case: &TestCase, reach: &mut Reached) {
    let mut heard = vec![draw_outcome(case)];
    let mut kept = stored(heard[0]);
    for _ in 0..case.draw(gs::integers::<u8>().max_value(6)) {
        let next = stored(draw_outcome(case));
        let before = kept.outcome;
        let decided = next.precedence_over(&kept);
        heard.push(next.outcome);
        let expected = expected_after(&heard).unwrap();
        let is_wait = |outcome| matches!(outcome, MessageOutcome::StillWaiting { .. });
        let is_refusal = |outcome| matches!(outcome, MessageOutcome::Refused { .. });
        match decided {
            OutcomePrecedence::Replace => {
                reach.mark(match (is_wait(before), is_refusal(next.outcome)) {
                    (true, true) => "a refusal replaced the wait",
                    (true, false) => "an ending replaced the wait",
                    (false, _) => "a stronger ending replaced a weaker one",
                });
                kept = next;
            }
            OutcomePrecedence::Keep if is_wait(next.outcome) => {
                reach.mark(if is_wait(before) {
                    "a second wait changed nothing"
                } else {
                    "a late wait never replaced an ending"
                });
            }
            OutcomePrecedence::Keep => {}
            OutcomePrecedence::ContradictoryFinal => {
                assert!(is_refusal(before) && is_refusal(next.outcome));
                assert_ne!(before, next.outcome);
                reach.mark("two refusals contradict");
            }
        }
        assert_eq!(kept.outcome, expected, "heard {heard:?}");
    }
}
