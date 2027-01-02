use super::*;
use switchboard_session_account_switch::machine::{
    ManualAccountSwitchMachine as Machine, Migration, Rollback,
};

#[test]
fn fresh_client_can_retry_cancel_timing_and_pending_remains_visible() {
    let request = SwitchRequest {
        request_id: "019f0000-0000-7000-8000-000000000001".parse().expect("id"),
        switch_id: "019f0000-0000-7000-8000-000000000002".parse().expect("id"),
        route: Route::Antigravity { from: "a".into() },
        to: "b".into(),
        to_label: "B".into(),
        warnings: vec![],
        timing: Timing::CancelActiveTurnAndContinue,
    };
    let pending = State::RollbackPending {
        rollback: Rollback {
            migration: Migration {
                request: request.clone(),
                backup_dir: "backup".into(),
                journal: Default::default(),
            },
            reason: "load".into(),
            pending_reason: None,
        },
        last_error: "locked".into(),
    };
    let snapshot = view(&pending);
    let View::RollbackPending {
        request_id,
        to_profile_id,
        timing,
        ..
    } = snapshot.clone()
    else {
        panic!("missing retry identity")
    };
    let retry = Event::SwitchRequested {
        request: SwitchRequest {
            request_id: request_id.parse().expect("request"),
            to: to_profile_id,
            timing,
            ..request
        },
        turn: TurnActivity::Idle,
        driver_authorized: true,
    };
    for event in [retry, Event::RollbackRetryTriggered, Event::RouterRestarted] {
        let (closing, effects) = Machine::transition(pending.clone(), event);
        assert_eq!(effects.last(), Some(&Effect::CloseAndPollTargetDbHolders));
        assert_eq!(view(&closing), snapshot);
        let (rolling, _) = Machine::transition(closing, Event::TargetQuiesced);
        assert_eq!(view(&rolling), snapshot);
    }
}
