//! A registered Codex holder uses the existing Central approval wire end to end.
use super::fixture::JoinedApprovalStack;
use approval_request_protocol::{
    Answer, ApprovalDecideReply, ApprovalReadReply, Label, Location, OfferedOption,
    OfferedOptionId, OfferedOptions, OptionEffect, OptionLifetime, ToolInput, ToolKind,
    ToolRequestOffer, ToolRequestOfferFields,
};
use central_person_link_client::approvals::ApprovalDecisionOutcome;
use codex_acp_adapter::{CodexAdmission, CodexApprovals};
use serde_json::json;

#[tokio::test]
async fn codex_session_offer_and_exact_reply_cross_the_joined_stack() {
    let stack = JoinedApprovalStack::start().await;
    let thread = "019f0000-0000-7000-8000-00000000ce01";
    let turn = "019f0000-0000-7000-8000-00000000ce02";
    let target = stack.session_ref_for_endpoint("codex-local", thread);
    let central = stack
        .register_target_with_central(target.clone(), thread)
        .await;
    let registry = CodexApprovals::default();
    registry
        .attach(target.endpoint, stack.core.codex_attachment.clone())
        .unwrap();
    let generation = serde_json::from_value(json!({"serviceEpoch":thread,"generation":1})).unwrap();
    let mut reader = registry.accept_turn(&generation, thread, turn).unwrap();
    let allow = OfferedOptionId::new(1).unwrap();
    let callback = json!({"method":"item/commandExecution/requestApproval","id":71,
        "params":{"threadId":thread,"turnId":turn,"itemId":"cmd-1","command":"echo ok",
            "reason":"Check output","cwd":"/work","environmentId":"local","availableDecisions":["accept","cancel"]}});
    let offer = ToolRequestOffer::new(ToolRequestOfferFields {
        title: "Execute command".into(),
        kind: ToolKind::Execute,
        tool: None,
        input: ToolInput::Reported {
            json: callback["params"].to_string(),
        },
        locations: vec![Location {
            path: "/work".into(),
            line: None,
        }],
        texts: vec![],
        changes: vec![],
        attachments: vec![],
        options: OfferedOptions::new(vec![
            OfferedOption {
                id: allow.clone(),
                label: Label::new("Allow once").unwrap(),
                effect: OptionEffect::Allow,
                lasts: OptionLifetime::ThisRequest {},
            },
            OfferedOption {
                id: OfferedOptionId::new(2).unwrap(),
                label: Label::new("Deny").unwrap(),
                effect: OptionEffect::Decline,
                lasts: OptionLifetime::ThisRequest {},
            },
        ])
        .unwrap(),
    })
    .unwrap();
    assert!(matches!(
        reader.admit(&callback),
        CodexAdmission::Waiting(_)
    ));
    let mut person = stack.signin.client();
    let pending = JoinedApprovalStack::wait_pending_approvals(&mut person, 1).await;
    assert_eq!(pending.len(), 1);
    let waiting = pending.first().unwrap();
    assert_eq!(waiting.session_id, central);
    let id = waiting.request_id.clone();
    let ApprovalReadReply::Request { view } = person.read_approval(id.clone()).await.unwrap()
    else {
        panic!("missing Codex approval")
    };
    assert_eq!(view.provider_tool_request_offer(), Some(&offer));
    let result = person
        .decide_approval(
            id.clone(),
            "019f0000-0000-7000-8000-00000000ce03".parse().unwrap(),
            Answer::Approval { option_id: allow },
        )
        .await
        .unwrap();
    assert!(matches!(
        result,
        ApprovalDecisionOutcome::Reply(ApprovalDecideReply::SavedDecision { .. })
    ));
    let reply = reader.next_reply().await.unwrap();
    assert_eq!(reply.id, json!(71));
    assert_eq!(reply.result, Ok(json!({"decision":"accept"})));
    JoinedApprovalStack::wait_approval_received_by_holder(&mut person, &id).await;
    drop(reader);

    // Same installed custody, but no registration record for this thread.
    let unknown = "019f0000-0000-7000-8000-00000000ce04";
    let mut unregistered = registry.accept_turn(&generation, unknown, turn).unwrap();
    let mut callback = callback;
    callback["params"]["threadId"] = json!(unknown);
    assert!(matches!(
        unregistered.admit(&callback),
        CodexAdmission::Waiting(_)
    ));
    let refused = unregistered.next_reply().await.unwrap();
    assert_eq!(refused.id, json!(71));
    assert_eq!(refused.result, Err("Approval session is not registered"));
    drop(unregistered);
    drop(person);
    stack.close().await;
}
