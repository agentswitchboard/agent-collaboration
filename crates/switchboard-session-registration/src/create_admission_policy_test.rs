//! Unit tests for `create_admission_policy`.

use collaboration_protocol::{ConversationOperationFailureKind, OperationId};

use super::check_unproven_create_refusal;

#[test]
fn unproven_create_without_registrar_fails_closed_with_authentication_required() {
    let op = OperationId::try_from("019c0000-0000-7000-8000-00000000c101".to_owned()).expect("op");
    let refused = check_unproven_create_refusal(op.clone(), None);
    assert_eq!(
        refused.kind,
        ConversationOperationFailureKind::AuthenticationRequired
    );
    assert_eq!(refused.operation_id, Some(op));
    assert!(
        String::from(refused.message).contains("session authentication"),
        "refusal message must name session authentication"
    );
}
