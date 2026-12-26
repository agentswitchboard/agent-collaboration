use super::*;

fn failed(target: Option<SessionRef>) -> ProviderOperationCompletion {
    ProviderOperationCompletion::Failure(failure(
        ConversationOperationFailureKind::ProtocolViolation,
        ConversationOperationFailureStage::Settlement,
        ProviderOperationEffect::Applied,
        "the provider refused a setting and closed the session",
        OperationId::try_from("019f0000-0000-7000-8000-000000000001".to_owned()).unwrap(),
        target,
    ))
}

#[test]
fn a_failed_create_gives_up_the_session_it_names_and_records_none() {
    let target: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {
            "serviceId": "019f0000-0000-7000-8000-000000000002",
            "endpointId": "claude-local",
        },
        "sessionId": "closed-again",
    }))
    .unwrap();
    let named = failed(Some(target.clone()));
    assert_eq!(given_up(&named), Some(&target));
    assert!(created_record(&named).is_none());
    assert_eq!(given_up(&failed(None)), None);
}
