use super::{FinishReason, WakeState};
use serde_json::json;

#[test]
fn a_finished_wake_carries_its_reason_on_a_closed_tag() {
    let cases = [
        (WakeState::Active, json!({"state": "active"})),
        (WakeState::Paused, json!({"state": "paused"})),
        (WakeState::Cancelled, json!({"state": "cancelled"})),
        (
            WakeState::Finished {
                reason: FinishReason::Completed,
            },
            json!({"state": "finished", "reason": "completed"}),
        ),
        (
            WakeState::Finished {
                reason: FinishReason::TimeLimit,
            },
            json!({"state": "finished", "reason": "timeLimit"}),
        ),
    ];
    for (state, wire) in cases {
        assert_eq!(serde_json::to_value(state).unwrap(), wire);
        assert_eq!(serde_json::from_value::<WakeState>(wire).unwrap(), state);
    }
}

#[test]
fn expired_and_open_shapes_are_refused() {
    for refused in [
        json!({"state": "expired"}),
        json!("expired"),
        json!("finished"),
        json!({"state": "finished"}),
        json!({"state": "finished", "reason": "expired"}),
        json!({"state": "finished", "reason": "completed", "extra": 1}),
        json!({"state": "active", "reason": "completed"}),
    ] {
        assert!(
            serde_json::from_value::<WakeState>(refused.clone()).is_err(),
            "{refused} must be refused"
        );
    }
}

#[test]
fn only_active_and_paused_wakes_hold_the_session_slot() {
    assert!(WakeState::Active.holds_slot());
    assert!(WakeState::Paused.holds_slot());
    assert!(!WakeState::Cancelled.holds_slot());
    for reason in [FinishReason::Completed, FinishReason::TimeLimit] {
        assert!(!WakeState::Finished { reason }.holds_slot());
    }
}
