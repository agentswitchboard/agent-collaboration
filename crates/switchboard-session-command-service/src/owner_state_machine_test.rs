use super::{
    AfterStop, AgentLiveState, GateEvent as Event, OwnerGateMachine, OwnerGateState, TurnEnding,
    TurnId,
};
use crate::command_core::OwnerState;
use crate::command_ports::AgentTurn;
use reach_test_support::ReachTracker;
use state_machine_core::check_state_machine_transitions;
use switchboard_session_log::QueuePauseReason;
#[test]
fn every_declared_fence_edge_is_reachable() {
    let turn: TurnId = "busy".parse().unwrap();
    let other: TurnId = "other".parse().unwrap();
    let events = [
        Event::BeginStopFence(turn.clone()),
        Event::RollbackStopFence(None),
        Event::ConfirmStopFence,
        Event::ObserveTurnStarted(Some(turn.clone())),
        Event::SettleTurnEnd(turn.clone(), TurnEnding::Cancelled),
        Event::AcceptRelease(None),
        Event::CloseTurn(None),
        Event::ObserveClosedCount(2),
        Event::RecordClosedCount(1),
        Event::OweClosurePause,
        Event::SetAuthorityWait(Some(2)),
        Event::SetAwaitingRecord(true),
        Event::SetPause(None),
        Event::RememberRelease("target".into(), "request".into()),
        Event::ResetRelease,
        Event::ResumeQueue,
        Event::RollbackStopFence(Some(turn.clone())),
        Event::SettleTurnEnd(other, TurnEnding::Cancelled),
        Event::AcceptRelease(Some(AgentLiveState {
            turn_stalled_on_quota: false,
            loaded: true,
            turn: AgentTurn::Stopping(turn.clone()),
            last_ended: None,
            capabilities: None,
        })),
        Event::AcceptRelease(Some(AgentLiveState {
            turn_stalled_on_quota: false,
            loaded: true,
            turn: AgentTurn::Idle,
            last_ended: Some((turn.clone(), TurnEnding::Cancelled)),
            capabilities: None,
        })),
    ];
    check_state_machine_transitions::<OwnerGateMachine>([None, Some(turn)].into_iter().flat_map(
        |stop_fence| {
            events.clone().into_iter().map(move |event| {
                (
                    OwnerGateState {
                        stop_fence: stop_fence.clone(),
                        ..OwnerGateState::default()
                    },
                    event,
                )
            })
        },
    ))
    .unwrap();
}
#[test]
fn stop_rollback_and_late_ends_preserve_the_right_release() {
    let mut reach = ReachTracker::new(&["rollback", "confirm", "settle", "duplicate"]);
    hegel::Hegel::new(|case| {
        let mut owner = OwnerState::default();
        let turn: TurnId = "current".parse().unwrap();
        let prior = case
            .draw(hegel::generators::booleans())
            .then(|| "prior".parse::<TurnId>().unwrap());
        if let Some(id) = prior.clone() {
            owner.advance_gate(Event::BeginStopFence(id));
        }
        owner.advance_gate(Event::BeginStopFence(turn.clone()));
        assert_eq!(owner.gate.stop_fence.as_ref(), Some(&turn));
        owner.advance_gate(Event::RollbackStopFence(prior.clone()));
        assert_eq!(owner.gate.stop_fence, prior);
        reach.mark("rollback");
        owner.advance_gate(Event::BeginStopFence(turn.clone()));
        owner.advance_gate(Event::ResumeQueue);
        owner.advance_gate(Event::SetAuthorityWait(Some(
            case.draw(hegel::generators::integers::<u64>()),
        )));
        owner.advance_gate(Event::ConfirmStopFence);
        assert!(
            owner.gate.authority_wait.is_none()
                && matches!(owner.gate.after_stop, AfterStop::Pause)
        );
        reach.mark("confirm");
        owner.advance_gate(Event::SettleTurnEnd(turn.clone(), TurnEnding::Cancelled));
        assert!(owner.gate.stop_fence.is_none());
        assert_eq!(owner.gate.pause_owed, Some(QueuePauseReason::UserInterrupt));
        reach.mark("settle");
        owner.advance_gate(Event::AcceptRelease(None));
        owner.advance_gate(Event::SettleTurnEnd(turn, TurnEnding::Cancelled));
        assert!(owner.gate.pause_owed.is_none());
        reach.mark("duplicate");
    })
    .run();
    reach.assert_all_reached();
}
