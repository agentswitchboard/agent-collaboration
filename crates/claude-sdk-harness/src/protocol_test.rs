use super::{BridgeError, Failure, Frame};
use serde_json::json;

#[test]
fn setting_refusal_preserves_the_reason_and_never_means_outcome_unknown() {
    for (message, expected) in [
        (Some("Bypass is disabled"), "Bypass is disabled"),
        (None, "Claude refused the requested setting"),
    ] {
        let error = Failure {
            code: "setting_refused".into(),
            message: message.map(String::from),
        }
        .into_error();
        assert!(matches!(error, BridgeError::Refused(detail) if detail == expected));
    }
}

#[test]
fn conversation_reset_accepts_only_nonempty_nul_free_ids_within_the_byte_limit() {
    for (id, valid) in [
        (String::new(), false),
        ("a\0b".into(), false),
        ("a".repeat(4097), false),
        ("é".repeat(2049), false),
        ("x".into(), true),
        ("é".repeat(2048), true),
    ] {
        let Frame::Notification(note) = serde_json::from_value(json!({
            "type": "notification",
            "method": "session/conversation_reset",
            "params": {"sessionId": "outer", "newSessionId": id, "trigger": "clear"}
        }))
        .unwrap() else {
            panic!("expected a reset notification")
        };
        assert_eq!(
            note.reset_target().map(|target| target.0),
            valid.then_some(id)
        );
    }
}
