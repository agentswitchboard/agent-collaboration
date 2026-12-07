use super::{
    JoinDecision, JoinRequestEffect, JoinRequestEvent, JoinRequestRefusal, JoinRequestStatus,
    SupersedeCause, WorkspaceJoinRequestMachine,
};
use state_machine_core::check_state_machine_transitions;
use workspace_model::workspace_membership::{
    GovernanceEventAction as Action, JoinRequestResolution as Reason, JoinRequestState as State,
};

fn every_event() -> Vec<JoinRequestEvent> {
    let mut events = vec![
        JoinRequestEvent::Withdraw,
        JoinRequestEvent::Expire,
        JoinRequestEvent::Supersede(SupersedeCause::DirectEnrollment),
        JoinRequestEvent::Supersede(SupersedeCause::WorkspaceArchived),
    ];
    for decision in [JoinDecision::Approve, JoinDecision::Decline] {
        for requester_standing_unchanged in [true, false] {
            events.push(JoinRequestEvent::Decide {
                decision,
                requester_standing_unchanged,
            });
        }
    }
    events
}

#[test]
fn the_machine_takes_exactly_its_declared_moves() {
    let ended = JoinRequestStatus::Ended {
        state: State::Approved,
        resolution: Reason::ManagerApproved,
    };
    let cases = [JoinRequestStatus::Pending, ended]
        .into_iter()
        .flat_map(|status| every_event().into_iter().map(move |event| (status, event)));
    assert_eq!(
        check_state_machine_transitions::<WorkspaceJoinRequestMachine>(cases),
        Ok(())
    );
}

/// DA-R3: every way a pending request ends, its reason, its audit action, and
/// that only an approval with unchanged standing enrolls the requester.
#[test]
fn each_ending_has_its_designed_reason_and_effect() {
    let end = |event| WorkspaceJoinRequestMachine::apply(JoinRequestStatus::Pending, event);
    let expect = |state, resolution, governance_action, enroll_requester| {
        Ok((
            JoinRequestStatus::Ended { state, resolution },
            JoinRequestEffect {
                governance_action,
                enroll_requester,
            },
        ))
    };
    assert_eq!(
        end(JoinRequestEvent::Withdraw),
        expect(
            State::Withdrawn,
            Reason::RequesterWithdrew,
            Action::JoinWithdrawn,
            false
        )
    );
    assert_eq!(
        end(JoinRequestEvent::Expire),
        expect(State::Expired, Reason::Expired, Action::JoinExpired, false)
    );
    assert_eq!(
        end(JoinRequestEvent::Decide {
            decision: JoinDecision::Approve,
            requester_standing_unchanged: true
        }),
        expect(
            State::Approved,
            Reason::ManagerApproved,
            Action::JoinApproved,
            true
        )
    );
    assert_eq!(
        end(JoinRequestEvent::Decide {
            decision: JoinDecision::Decline,
            requester_standing_unchanged: true
        }),
        expect(
            State::Declined,
            Reason::ManagerDeclined,
            Action::JoinDeclined,
            false
        )
    );
    for decision in [JoinDecision::Approve, JoinDecision::Decline] {
        assert_eq!(
            end(JoinRequestEvent::Decide {
                decision,
                requester_standing_unchanged: false
            }),
            expect(
                State::Declined,
                Reason::RequesterStandingChanged,
                Action::JoinDeclined,
                false
            )
        );
    }
    assert_eq!(
        end(JoinRequestEvent::Supersede(
            SupersedeCause::WorkspaceArchived
        )),
        expect(
            State::Superseded,
            Reason::WorkspaceArchived,
            Action::JoinSuperseded,
            false
        )
    );
    assert_eq!(
        end(JoinRequestEvent::Supersede(
            SupersedeCause::DirectEnrollment
        )),
        expect(
            State::Superseded,
            Reason::DirectEnrollment,
            Action::JoinSuperseded,
            false
        )
    );
}

/// Every ending agrees with the wire's outcome rules, and an ended request
/// refuses every further event.
#[test]
fn endings_satisfy_the_wire_outcome_rules_and_stay_ended() {
    for event in every_event() {
        let (ended, _) =
            WorkspaceJoinRequestMachine::apply(JoinRequestStatus::Pending, event).unwrap();
        assert_eq!(ended.state().check_resolution(ended.resolution()), Ok(()));
        for later in every_event() {
            assert_eq!(
                WorkspaceJoinRequestMachine::apply(ended, later),
                Err(JoinRequestRefusal::AlreadyTerminal)
            );
        }
    }
}
