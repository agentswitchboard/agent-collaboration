#![cfg(test)]
//! Transport and lifecycle observations exercise the public provider.
mod driving;
mod fixture;
mod installed;
mod observed_turns;
mod scripted;
mod shared_requests;
mod simulated;
mod turn_failures;
mod wire_fixture;
mod wire_history;
mod wire_limits;
mod wire_paging;
mod wire_recovery;
use codex_app_server_harness::session_machines::{CodexReconnectMachine, LinkEvent, LinkState};
use state_machine_core::StateMachine;
#[test]
fn loss_requires_a_child_check_before_reconnecting() {
    let (state, _) =
        CodexReconnectMachine::transition(&LinkState::Connected, LinkEvent::Cut).unwrap();
    assert_eq!(state, LinkState::CheckingChild);
    assert!(CodexReconnectMachine::transition(&state, LinkEvent::Loaded).is_err());
}
