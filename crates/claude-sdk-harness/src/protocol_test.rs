use super::Frame;
use serde_json::json;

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
