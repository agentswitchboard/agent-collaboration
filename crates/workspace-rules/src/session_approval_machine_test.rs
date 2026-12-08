use super::{
    SessionApprovalDecision as Decision, SessionApprovalEvent as Event, SessionApprovalMachine,
    SessionApprovalRefusal as Refusal, SessionApprovalStatus as Status,
};
use state_machine_core::check_state_machine_transitions;
use workspace_model::workspace_membership::{
    GovernanceEventAction as Action, JoinRequestResolution as Reason, JoinRequestState as State,
};

const EVENTS: [Event; 5] = [
    Event::Decide(Decision::Approve),
    Event::Decide(Decision::Decline),
    Event::Withdraw,
    Event::Expire,
    Event::Consume,
];

fn every_status() -> [Status; 6] {
    [
        Status::Pending,
        Status::Approved { consumed: false },
        Status::Approved { consumed: true },
        Status::Closed {
            state: State::Declined,
            resolution: Reason::ManagerDeclined,
        },
        Status::Closed {
            state: State::Withdrawn,
            resolution: Reason::RequesterWithdrew,
        },
        Status::Closed {
            state: State::Expired,
            resolution: Reason::Expired,
        },
    ]
}

#[test]
fn the_machine_takes_exactly_its_declared_moves() {
    let cases = every_status()
        .into_iter()
        .flat_map(|status| EVENTS.into_iter().map(move |event| (status, event)));
    assert_eq!(
        check_state_machine_transitions::<SessionApprovalMachine>(cases),
        Ok(())
    );
}

/// P1: a pending approval is decided, withdrawn or expired once, with its
/// audit action; only an approved one is used, and only once.
#[test]
fn each_move_has_its_designed_status_and_audit_action() {
    let apply = SessionApprovalMachine::apply;
    assert_eq!(
        apply(Status::Pending, Event::Decide(Decision::Approve)),
        Ok((
            Status::Approved { consumed: false },
            Action::SessionApprovalApproved
        ))
    );
    assert_eq!(
        apply(Status::Pending, Event::Decide(Decision::Decline)),
        Ok((
            Status::Closed {
                state: State::Declined,
                resolution: Reason::ManagerDeclined
            },
            Action::SessionApprovalDeclined
        ))
    );
    assert_eq!(
        apply(Status::Pending, Event::Withdraw),
        Ok((
            Status::Closed {
                state: State::Withdrawn,
                resolution: Reason::RequesterWithdrew
            },
            Action::SessionApprovalWithdrawn
        ))
    );
    assert_eq!(
        apply(Status::Pending, Event::Expire),
        Ok((
            Status::Closed {
                state: State::Expired,
                resolution: Reason::Expired
            },
            Action::SessionApprovalExpired
        ))
    );
    assert_eq!(
        apply(Status::Approved { consumed: false }, Event::Consume),
        Ok((
            Status::Approved { consumed: true },
            Action::SessionApprovalConsumed
        ))
    );
}

/// Replays and out-of-order uses are refused and change nothing.
#[test]
fn refusals_name_why_nothing_changed() {
    let apply = SessionApprovalMachine::apply;
    assert_eq!(
        apply(Status::Approved { consumed: true }, Event::Consume),
        Err(Refusal::AlreadyConsumed)
    );
    assert_eq!(
        apply(Status::Pending, Event::Consume),
        Err(Refusal::NotApproved)
    );
    for status in every_status().into_iter().skip(1) {
        for event in [
            Event::Decide(Decision::Approve),
            Event::Decide(Decision::Decline),
            Event::Withdraw,
            Event::Expire,
        ] {
            assert_eq!(
                apply(status, event),
                Err(Refusal::AlreadyTerminal),
                "{status:?}"
            );
        }
    }
    for closed in every_status().into_iter().skip(3) {
        assert_eq!(apply(closed, Event::Consume), Err(Refusal::NotApproved));
    }
}

/// Every stored state and resolution a status writes is consistent.
#[test]
fn every_status_writes_a_consistent_outcome() {
    for status in every_status() {
        assert_eq!(status.state().check_resolution(status.resolution()), Ok(()));
    }
}

/// Any sequence of events keeps the one-use rule: at most one Consume moves.
#[hegel::test(test_cases = 200)]
fn an_approval_is_used_at_most_once(case: hegel::TestCase) {
    use hegel::generators as gs;
    let events: Vec<Event> = case.draw(gs::vecs(gs::sampled_from(EVENTS.to_vec())).max_size(12));
    let mut status = Status::Pending;
    let mut uses = 0;
    for event in events {
        if let Ok((next, action)) = SessionApprovalMachine::apply(status, event) {
            if action == Action::SessionApprovalConsumed {
                uses += 1;
            }
            status = next;
        }
    }
    assert!(uses <= 1);
    assert_eq!(uses == 1, status == Status::Approved { consumed: true });
}
