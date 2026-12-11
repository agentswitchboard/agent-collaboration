use super::{
    MCP_APPROVAL_CONSUME_WINDOW_MS, McpToolApprovalEffect as Effect, McpToolApprovalEvent as Event,
    McpToolApprovalMachine as Machine, McpToolApprovalOutcomeError as Outcome,
    McpToolApprovalRefusal as Refusal, McpToolApprovalStatus as Status,
};
use central_engine_test_support::reach::ReachTracker;
use state_machine_core::{StateMachine, StateTag, check_state_machine_transitions};
use workspace_model::PersonId;
use workspace_model::mcp_control_plane::McpDispatchLeaseId;

const EXPIRES: i64 = 1_000_000;
const ALICE: &str = "019f0000-0000-7000-8000-0000000a11ce";
const QUINN: &str = "019f0000-0000-7000-8000-00000000b0b0";
const LEASE: &str = "019f0000-0000-7000-8000-00000000e1e1";

fn person(id: &str) -> PersonId {
    id.parse().unwrap()
}

fn lease() -> McpDispatchLeaseId {
    LEASE.parse().unwrap()
}

fn pending(owner: Option<&str>) -> Status {
    Status::Pending {
        expires_at_ms: EXPIRES,
        required_approver: owner.map(person),
    }
}

fn approved(deadline: i64) -> Status {
    Status::ApprovedUnconsumed {
        decided_by: person(ALICE),
        consume_deadline_ms: deadline,
    }
}

fn every_status() -> Vec<Status> {
    vec![
        pending(None),
        pending(Some(ALICE)),
        approved(EXPIRES),
        Status::Consumed {
            decided_by: person(ALICE),
            armed_lease: lease(),
        },
        Status::Declined {
            decided_by: person(ALICE),
        },
        Status::Withdrawn,
        Status::Expired,
        Status::Superseded,
    ]
}

fn every_event() -> Vec<Event> {
    let mut events = Vec::new();
    for at in [EXPIRES - 1, EXPIRES] {
        for who in [ALICE, QUINN] {
            events.push(Event::Approve {
                approver: person(who),
                now_ms: at,
            });
            events.push(Event::Decline {
                approver: person(who),
                now_ms: at,
            });
        }
        events.push(Event::Expire { now_ms: at });
        events.push(Event::Consume {
            lease: lease(),
            now_ms: at,
        });
    }
    // Past any consume deadline an approval decided before EXPIRES could hold.
    let late = EXPIRES + MCP_APPROVAL_CONSUME_WINDOW_MS;
    events.push(Event::Expire { now_ms: late });
    events.push(Event::Consume {
        lease: lease(),
        now_ms: late,
    });
    events.push(Event::Withdraw);
    events.push(Event::Supersede);
    events
}

#[test]
fn the_machine_takes_exactly_its_declared_moves() {
    let cases = every_status().into_iter().flat_map(|status| {
        every_event()
            .into_iter()
            .map(move |event| (status.clone(), event))
    });
    assert_eq!(check_state_machine_transitions::<Machine>(cases), Ok(()));
}

/// R4 / F-35: only the pinned owner decides a personal approval; any member
/// may decide an org one (the ApproveToolCalls gate lives in Central).
#[test]
fn a_personal_approval_is_decided_only_by_its_owner() {
    for event in [
        Event::Approve {
            approver: person(QUINN),
            now_ms: 1,
        },
        Event::Decline {
            approver: person(QUINN),
            now_ms: 1,
        },
    ] {
        assert_eq!(
            Machine::apply(&pending(Some(ALICE)), event.clone()),
            Err(Outcome::Refused(Refusal::ApproverNotPermitted))
        );
        assert!(Machine::apply(&pending(None), event).is_ok());
    }
    let (next, effects) = Machine::apply(
        &pending(Some(ALICE)),
        Event::Approve {
            approver: person(ALICE),
            now_ms: 5,
        },
    )
    .unwrap();
    assert_eq!(next, approved(5 + MCP_APPROVAL_CONSUME_WINDOW_MS));
    assert_eq!(
        effects,
        vec![Effect::ScheduleConsumeDeadline {
            consume_deadline_ms: 5 + MCP_APPROVAL_CONSUME_WINDOW_MS
        }]
    );
}

/// R5 / V3: one consume arms; a replay is `AlreadyConsumed`; past the consume
/// deadline the approval only expires and closes not-dispatched.
#[test]
fn an_approval_is_consumed_once_before_its_deadline() {
    let (consumed, effects) = Machine::apply(
        &approved(100),
        Event::Consume {
            lease: lease(),
            now_ms: 99,
        },
    )
    .unwrap();
    assert_eq!(effects, vec![Effect::ArmOperation { lease: lease() }]);
    assert_eq!(
        Machine::apply(
            &consumed,
            Event::Consume {
                lease: lease(),
                now_ms: 99
            }
        ),
        Err(Outcome::Refused(Refusal::AlreadyConsumed))
    );
    assert_eq!(
        Machine::apply(
            &approved(100),
            Event::Consume {
                lease: lease(),
                now_ms: 100
            }
        ),
        Err(Outcome::Refused(Refusal::ConsumeDeadlinePassed))
    );
    assert_eq!(
        Machine::apply(&approved(100), Event::Expire { now_ms: 99 }),
        Err(Outcome::Refused(Refusal::DeadlineNotReached))
    );
    assert_eq!(
        Machine::apply(&approved(100), Event::Expire { now_ms: 100 }),
        Ok((Status::Expired, vec![Effect::CloseOperationNotDispatched]))
    );
    assert_eq!(
        Machine::apply(
            &pending(None),
            Event::Consume {
                lease: lease(),
                now_ms: 1
            }
        ),
        Err(Outcome::Refused(Refusal::NotApproved))
    );
}

#[test]
fn a_decision_at_or_after_expiry_is_refused_and_endings_close_not_dispatched() {
    assert_eq!(
        Machine::apply(
            &pending(None),
            Event::Approve {
                approver: person(ALICE),
                now_ms: EXPIRES
            }
        ),
        Err(Outcome::Refused(Refusal::ApprovalWindowClosed))
    );
    for (event, ended) in [
        (Event::Withdraw, Status::Withdrawn),
        (Event::Supersede, Status::Superseded),
        (Event::Expire { now_ms: EXPIRES }, Status::Expired),
        (
            Event::Decline {
                approver: person(ALICE),
                now_ms: 1,
            },
            Status::Declined {
                decided_by: person(ALICE),
            },
        ),
    ] {
        assert_eq!(
            Machine::apply(&pending(None), event),
            Ok((ended, vec![Effect::CloseOperationNotDispatched]))
        );
    }
}

/// Every declared edge and every refusal, as the campaign records them.
const APPROVAL_REACH: [&str; 13] = [
    "pending->approved_unconsumed",
    "pending->declined",
    "pending->withdrawn",
    "pending->superseded",
    "pending->expired",
    "approved_unconsumed->consumed",
    "approved_unconsumed->expired",
    "refused:approver_not_permitted",
    "refused:approval_window_closed",
    "refused:not_approved",
    "refused:already_consumed",
    "refused:consume_deadline_passed",
    "refused:deadline_not_reached",
];

/// V3 campaign: any generated sequence consumes at most once, consumes only
/// after a permitted approval, and reaches every declared edge and refusal.
#[test]
fn generated_histories_consume_at_most_once_and_reach_every_edge() {
    let mut reach = ReachTracker::new(&APPROVAL_REACH);
    hegel::Hegel::new(|case| approval_history_consumes_at_most_once(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(500))
        .run();
    eprintln!("mcp tool approval reach: {reach:?}");
    reach.assert_all_reached();
}

fn label(text: &str) -> &'static str {
    APPROVAL_REACH
        .iter()
        .find(|known| **known == text)
        .copied()
        .unwrap_or("unknown")
}

fn approval_history_consumes_at_most_once(case: &hegel::TestCase, reach: &mut ReachTracker) {
    use hegel::generators as gs;
    use state_machine_core::RefusalTag;
    let owner = case.draw(gs::booleans());
    let mut status = pending(owner.then_some(ALICE));
    let events = case.draw(gs::vecs(gs::sampled_from(every_event())).max_size(10));
    let mut consumes = 0;
    let mut seen = Vec::new();
    for event in events {
        let from = status.state_tag();
        match <Machine as StateMachine>::transition(&status, event) {
            Ok((next, effects)) => {
                seen.push(label(&format!("{from}->{}", next.state_tag())));
                if effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::ArmOperation { .. }))
                {
                    consumes += 1;
                }
                status = next;
            }
            Err(state_machine_core::TransitionError::Domain(refusal)) => {
                seen.push(label(&format!("refused:{}", refusal.refusal_tag())));
            }
            Err(_) => {}
        }
    }
    // Assert first; the history counts toward reach only once it held.
    assert!(consumes <= 1);
    assert_eq!(consumes == 1, matches!(status, Status::Consumed { .. }));
    if let Status::Consumed { decided_by, .. } = &status {
        assert!(!owner || decided_by == &person(ALICE));
    }
    assert!(!seen.contains(&"unknown"), "{seen:?}");
    for reached in seen {
        reach.mark(reached);
    }
}
