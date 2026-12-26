use super::{ConversationClientError, conversation_tool_result};

#[test]
fn account_login_refusal_keeps_both_sentences_in_the_mcp_error() {
    let message = "This session belongs to account \"work\", which needs a new sign-in because its sign-in has ended or was revoked. The owner can sign in again in Switchboard on the Machines page, under \"Harnesses & accounts\" on this Mac. The session stays with it.";
    let failure = serde_json::from_value(serde_json::json!({
        "kind":"authenticationRequired","stage":"binding","effect":"none","message":message,
        "providerCode":-32000
    }))
    .unwrap();
    let result = conversation_tool_result::<()>(
        Err(ConversationClientError::OperationFailure(Box::new(failure))),
        None,
    );
    assert_eq!(result.is_error, Some(true));
    let structured = result.structured_content.unwrap();
    assert_eq!(structured["message"], message);
    assert_eq!(structured["providerCode"], -32000);
}
