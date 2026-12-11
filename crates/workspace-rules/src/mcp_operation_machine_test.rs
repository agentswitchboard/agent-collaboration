use super::{
    MCP_OPERATION_ARMED_DEADLINE_MS, MCP_OPERATION_MAX_RESULT_BYTES, McpOperationEffect as Effect,
    McpOperationEvent as Event, McpOperationMachine as Machine,
    McpOperationOutcomeError as Outcome, McpOperationRefusal as Refusal,
    McpOperationStatus as Status, SettledAmbiguousReason,
};
use central_engine_test_support::reach::ReachTracker;
use state_machine_core::{
    RefusalTag, StateMachine, StateTag, TransitionError, check_state_machine_transitions,
};
use workspace_model::mcp_control_plane::{
    McpAmbiguousReason, McpDispatchLeaseId, McpNotDispatchedReason, McpToolApprovalId,
};

const LEASE: &str = "019f0000-0000-7000-8000-00000000e1e1";
const OTHER_LEASE: &str = "019f0000-0000-7000-8000-00000000e1e2";
const APPROVAL: &str = "019f0000-0000-7000-8000-00000000a001";
const NOW: i64 = 1_000;

fn lease(id: &str) -> McpDispatchLeaseId {
    id.parse().unwrap()
}

fn armed() -> Status {
    Status::Armed {
        lease: lease(LEASE),
        armed_deadline_ms: NOW + MCP_OPERATION_ARMED_DEADLINE_MS,
    }
}

fn every_status() -> Vec<Status> {
    vec![
        Status::Ready,
        Status::Pending {
            approval: APPROVAL.parse::<McpToolApprovalId>().unwrap(),
        },
        armed(),
        Status::Completed {
            lease: lease(LEASE),
            result_size_bytes: 10,
        },
        Status::Ambiguous {
            reason: McpAmbiguousReason::ArmedDeadlineElapsed,
        },
        Status::NotDispatched {
            reason: McpNotDispatchedReason::Declined,
        },
        Status::ResultExpired,
    ]
}

fn every_event() -> Vec<Event> {
    let deadline = NOW + MCP_OPERATION_ARMED_DEADLINE_MS;
    let mut events = vec![
        Event::Arm {
            lease: lease(LEASE),
            now_ms: NOW,
        },
        Event::CloseNotDispatched {
            reason: McpNotDispatchedReason::Expired,
        },
        Event::RetentionElapsed,
    ];
    for held in [LEASE, OTHER_LEASE] {
        for at in [deadline - 1, deadline] {
            for size in [1, MCP_OPERATION_MAX_RESULT_BYTES + 1] {
                events.push(Event::SettleCompleted {
                    lease: lease(held),
                    now_ms: at,
                    result_size_bytes: size,
                });
            }
        }
        events.push(Event::SettleAmbiguous {
            lease: lease(held),
            reason: SettledAmbiguousReason::VaultFetchTimeout,
        });
    }
    for at in [deadline - 1, deadline] {
        events.push(Event::ArmedDeadlineReached { now_ms: at });
    }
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

/// R5 / V3: arming schedules the +60s deadline; the sweep ends it ambiguous
/// without retry and a late settle is refused `AlreadyAmbiguous`.
#[test]
fn an_unsettled_arm_ends_ambiguous_and_refuses_a_late_settle() {
    let (status, effects) = Machine::apply(
        &Status::Ready,
        Event::Arm {
            lease: lease(LEASE),
            now_ms: NOW,
        },
    )
    .unwrap();
    assert_eq!(status, armed());
    assert_eq!(
        effects,
        vec![Effect::ScheduleArmedDeadline {
            armed_deadline_ms: NOW + MCP_OPERATION_ARMED_DEADLINE_MS
        }]
    );
    let deadline = NOW + MCP_OPERATION_ARMED_DEADLINE_MS;
    assert_eq!(
        Machine::apply(
            &armed(),
            Event::ArmedDeadlineReached {
                now_ms: deadline - 1
            }
        ),
        Err(Outcome::Refused(Refusal::DeadlineNotReached))
    );
    let (ambiguous, _) =
        Machine::apply(&armed(), Event::ArmedDeadlineReached { now_ms: deadline }).unwrap();
    assert_eq!(
        ambiguous,
        Status::Ambiguous {
            reason: McpAmbiguousReason::ArmedDeadlineElapsed
        }
    );
    assert_eq!(
        Machine::apply(
            &ambiguous,
            Event::SettleCompleted {
                lease: lease(LEASE),
                now_ms: deadline,
                result_size_bytes: 1
            }
        ),
        Err(Outcome::Refused(Refusal::AlreadyAmbiguous))
    );
}

#[test]
fn a_settle_needs_its_lease_its_deadline_and_a_bounded_result() {
    let deadline = NOW + MCP_OPERATION_ARMED_DEADLINE_MS;
    let settle = |held, at, size| Event::SettleCompleted {
        lease: lease(held),
        now_ms: at,
        result_size_bytes: size,
    };
    assert_eq!(
        Machine::apply(&armed(), settle(OTHER_LEASE, NOW, 1)),
        Err(Outcome::Refused(Refusal::LeaseMismatch))
    );
    assert_eq!(
        Machine::apply(&armed(), settle(LEASE, deadline, 1)),
        Err(Outcome::Refused(Refusal::ArmedDeadlinePassed))
    );
    assert_eq!(
        Machine::apply(
            &armed(),
            settle(LEASE, NOW, MCP_OPERATION_MAX_RESULT_BYTES + 1)
        ),
        Err(Outcome::Refused(Refusal::ResultTooLarge))
    );
    let (completed, effects) = Machine::apply(&armed(), settle(LEASE, NOW, 7)).unwrap();
    assert_eq!(
        effects,
        vec![Effect::StoreBoundedResult {
            lease: lease(LEASE)
        }]
    );
    // A repeat of the same settle is a duplicate, not a second result.
    assert_eq!(
        Machine::apply(&completed, settle(LEASE, NOW, 7)),
        Err(Outcome::Stale)
    );
}

#[test]
fn a_pending_operation_closes_not_dispatched_and_never_settles() {
    let pending = Status::Pending {
        approval: APPROVAL.parse().unwrap(),
    };
    assert_eq!(
        Machine::apply(
            &pending,
            Event::CloseNotDispatched {
                reason: McpNotDispatchedReason::Declined
            }
        ),
        Ok((
            Status::NotDispatched {
                reason: McpNotDispatchedReason::Declined
            },
            vec![Effect::ReportNotDispatched {
                reason: McpNotDispatchedReason::Declined
            }]
        ))
    );
    assert_eq!(
        Machine::apply(
            &pending,
            Event::SettleCompleted {
                lease: lease(LEASE),
                now_ms: NOW,
                result_size_bytes: 1
            }
        ),
        Err(Outcome::NotAllowed)
    );
}

const OPERATION_REACH: [&str; 12] = [
    "ready->armed",
    "pending->armed",
    "pending->not_dispatched",
    "armed->completed",
    "armed->ambiguous",
    "completed->result_expired",
    "refused:lease_mismatch",
    "refused:armed_deadline_passed",
    "refused:result_too_large",
    "refused:already_ambiguous",
    "refused:deadline_not_reached",
    "duplicate settle ignored",
];

/// V3 campaign: any generated history dispatches (arms) at most once, never
/// completes after ending ambiguous, and reaches every edge and refusal.
#[test]
fn generated_histories_arm_once_and_never_resurrect_an_ambiguous_operation() {
    let mut reach = ReachTracker::new(&OPERATION_REACH);
    hegel::Hegel::new(|case| operation_history_arms_once(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(500))
        .run();
    eprintln!("mcp operation reach: {reach:?}");
    reach.assert_all_reached();
}

fn label(text: &str) -> &'static str {
    OPERATION_REACH
        .iter()
        .find(|known| **known == text)
        .copied()
        .unwrap_or("unknown")
}

fn operation_history_arms_once(case: &hegel::TestCase, reach: &mut ReachTracker) {
    use hegel::generators as gs;
    let mut status = if case.draw(gs::booleans()) {
        Status::Ready
    } else {
        Status::Pending {
            approval: APPROVAL.parse().unwrap(),
        }
    };
    // Weighted toward the arm, the one valid settle, the retention step, the
    // early deadline tick and the two late or oversized settles, so every
    // reach label (the arm -> complete -> expire path, `deadline_not_reached`,
    // `armed_deadline_passed`, `result_too_large`) is generated on any seed.
    let mut weighted = every_event();
    for _ in 0..4 {
        weighted.push(Event::Arm {
            lease: lease(LEASE),
            now_ms: NOW,
        });
        weighted.push(Event::SettleCompleted {
            lease: lease(LEASE),
            now_ms: NOW,
            result_size_bytes: 1,
        });
        weighted.push(Event::RetentionElapsed);
        weighted.push(Event::ArmedDeadlineReached {
            now_ms: NOW + MCP_OPERATION_ARMED_DEADLINE_MS - 1,
        });
        weighted.push(Event::SettleCompleted {
            lease: lease(LEASE),
            now_ms: NOW + MCP_OPERATION_ARMED_DEADLINE_MS,
            result_size_bytes: 1,
        });
        weighted.push(Event::SettleCompleted {
            lease: lease(LEASE),
            now_ms: NOW,
            result_size_bytes: MCP_OPERATION_MAX_RESULT_BYTES + 1,
        });
    }
    let events = case.draw(gs::vecs(gs::sampled_from(weighted)).max_size(10));
    let mut arms = 0;
    let mut was_ambiguous = false;
    let mut seen = Vec::new();
    for event in events {
        let from = status.state_tag();
        let settle = matches!(
            event,
            Event::SettleCompleted { .. } | Event::SettleAmbiguous { .. }
        );
        match <Machine as StateMachine>::transition(&status, event) {
            Ok((next, _)) => {
                if matches!(next, Status::Armed { .. }) {
                    arms += 1;
                }
                if was_ambiguous {
                    panic!("an ambiguous operation moved to {next:?}");
                }
                was_ambiguous = matches!(next, Status::Ambiguous { .. });
                seen.push(label(&format!("{from}->{}", next.state_tag())));
                status = next;
            }
            Err(TransitionError::Domain(refusal)) => {
                seen.push(label(&format!("refused:{}", refusal.refusal_tag())));
            }
            Err(TransitionError::Stale) if settle && from == "completed" => {
                seen.push("duplicate settle ignored");
            }
            Err(_) => {}
        }
    }
    assert!(arms <= 1);
    assert!(!seen.contains(&"unknown"), "{seen:?}");
    for reached in seen {
        reach.mark(reached);
    }
}
