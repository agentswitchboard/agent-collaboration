use super::permission_differences;
use collaboration_protocol::PermissionDifference;
use serde_json::json;

#[test]
fn setup_reports_parse_closed_classes_and_accept_old_responses() {
    assert_eq!(permission_differences(&json!({})).unwrap(), vec![]);
    assert_eq!(
        permission_differences(
            &json!({"_meta":{"codexRouter":{"permissionDifferences":["writableRoots"]}}})
        )
        .unwrap(),
        vec![PermissionDifference::WritableRoots]
    );
    for invalid in [
        json!(["/private/path"]),
        json!(["unknown"]),
        json!("writableRoots"),
        json!(null),
    ] {
        assert!(
            permission_differences(
                &json!({"_meta":{"codexRouter":{"permissionDifferences":invalid}}})
            )
            .is_err()
        );
    }
}

#[test]
fn new_codex_metadata_includes_auto_and_preserves_requested_access() {
    let caller: collaboration_protocol::SessionRef = serde_json::from_value(json!({
        "endpoint":{"serviceId":"019abcde-f001-7a23-8b45-6789abcdef20","endpointId":"codex-local"},
        "sessionId":"caller"
    }))
    .unwrap();
    for access in ["write-restricted", "workspace-write"] {
        let request = super::ConversationCreateRequest {
            session_kind: None,
            operation_id: collaboration_protocol::OperationId::generate(),
            endpoint: caller.endpoint.clone(),
            cwd: "/fixture/project".into(),
            session: None,
            fork: None,
            model: Some("fixture".to_owned()),
            effort: Some("high".to_owned()),
            access: Some(access.to_owned()),
            created_by: Some(caller.clone()),
            approver: Some(caller.clone()),
            root_message_id: None,
            mode: None,
        };
        let params =
            super::codex_session_new_params(std::path::Path::new("/fixture"), &request).unwrap();
        assert_eq!(params["_meta"]["codexRouter"]["mode"], "auto");
        assert_eq!(params["_meta"]["codexRouter"]["access"], access);
    }
}
