//! Prove the distinction between the starter (controls) and the parent (approval routing).
use super::{
    fixture::{MacNode, TwoMacRemoteCreateStack, captured_token_for, post_mcp_http},
    fixture_central_rows::central_rows,
    parent_approval_probes::destinations,
    parent_approval_support::{coordination_at, request_state, text},
    parent_notice_wire_cases::raise_on_mac,
};
use approval_request_protocol::{Answer, ApprovalDecideReply, OfferedOptionId};
use central_link_protocol::session_lifecycle_rpc::EndFleetSessionRpc;
use central_person_link_client::approvals::ApprovalDecisionOutcome;
use central_storage::SqlValue;
use codex_router_test_support::FixtureResult;
use collaboration_protocol::{RequestedSessionKind, SessionRef};
use fleet_identity_protocol::{
    AttachmentGeneration, EndFleetSession, EndFleetSessionReply, EndSessionTarget, RouterEndCause,
};
use router_clock::RuntimeClock as _;
use serde_json::{Value, json};
use std::time::Duration;
use switchboard_message_system::CentralWorkOutcome;
use switchboard_session_store_contracts::ProviderRegistrationState;
use workspace_ids::CentralSessionId;

struct LiveSession {
    target: SessionRef,
    id: CentralSessionId,
    bearer: String,
}

async fn tool(
    mac: &MacNode,
    caller: &LiveSession,
    name: &str,
    args: Value,
) -> FixtureResult<Value> {
    let (status, body) = post_mcp_http(
        mac.mcp_addr,
        Some(&caller.bearer),
        &json!({
            "jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}
        }),
    )
    .await;
    assert_eq!(status, 200);
    let answer: Value = serde_json::from_str(&body)?;
    assert_ne!(
        answer.pointer("/result/isError"),
        Some(&json!(true)),
        "{name}: {answer}"
    );
    answer
        .pointer("/result/structuredContent")
        .cloned()
        .ok_or_else(|| format!("{name} missing output: {answer}").into())
}

async fn assert_ordinary(
    stack: &TwoMacRemoteCreateStack,
    session: &LiveSession,
    starter: &LiveSession,
) {
    let rows = central_rows(
        stack,
        "SELECT s.session_state,s.session_kind,s.creator_actor_id,d.parent_session_id FROM actor_machine_sessions s LEFT JOIN actor_delegates d ON d.delegate_session_id=s.central_session_id WHERE s.central_session_id=?",
        session.id.as_str(),
    )
    .await;
    assert_eq!(
        rows,
        vec![vec![
            text("active"),
            text("ordinary"),
            text(starter.id.as_str()),
            SqlValue::Null
        ]]
    );
}

async fn start(
    from: &MacNode,
    creator: &LiveSession,
    to: &MacNode,
    kind: RequestedSessionKind,
    operation: &str,
) -> FixtureResult<LiveSession> {
    let mut args = json!({"operationId":operation,"endpoint":to.endpoint,
        "workingDirectory":to.root.path(),"access":"workspace-write","mode":"acceptEdits",
        "createdBy":creator.target,"sessionKind":kind});
    if from.machine_id != to.machine_id {
        args.as_object_mut()
            .ok_or("create arguments must be an object")?
            .insert("targetMachineId".into(), json!(to.machine_id));
    }
    let created = tool(from, creator, "conversation_create", args).await?;
    assert_eq!(created.get("kind"), Some(&json!("created")), "{created}");
    let target: SessionRef = serde_json::from_value(
        created
            .get("target")
            .ok_or("missing session target")?
            .clone(),
    )?;
    assert_eq!(target.endpoint, to.endpoint);
    let Some(ProviderRegistrationState::Registered { binding, .. }) = to
        .store
        .lock()
        .await
        .provider_registration_state(&target)
        .await?
    else {
        return Err("created session did not register".into());
    };
    let bearer = captured_token_for(&to.capture_path, &String::from(target.session_id.clone()));
    Ok(LiveSession {
        target,
        id: binding.central_session_id,
        bearer,
    })
}

async fn owner_decides(
    stack: &TwoMacRemoteCreateStack,
    mac: &MacNode,
    session: &LiveSession,
    ordinal: u16,
) -> FixtureResult {
    let request = raise_on_mac(mac, &session.id, ordinal).await;
    let owner = vec![vec![text("people"), text("")]];
    assert_eq!(destinations(stack, &request).await, owner);
    let answer = stack
        .signin
        .client()
        .decide_approval(
            request.clone(),
            format!("019f0000-0000-7000-8000-00000000{ordinal:04x}").parse()?,
            Answer::Approval {
                option_id: OfferedOptionId::new(1)?,
            },
        )
        .await
        .map_err(|e| format!("owner decision failed: {e:?}"))?;
    assert!(matches!(
        answer,
        ApprovalDecisionOutcome::Reply(ApprovalDecideReply::SavedDecision { .. })
    ));
    assert_eq!(
        request_state(stack, &request)
            .await
            .first()
            .and_then(|r| r.first()),
        Some(&text("ended"))
    );
    assert_eq!(destinations(stack, &request).await, owner);
    Ok(())
}

async fn stack_with_starter() -> (TwoMacRemoteCreateStack, LiveSession) {
    let stack = TwoMacRemoteCreateStack::start().await;
    let (target, id, bearer) = stack
        .mac_a
        .start_operator_session(
            "019f0000-0000-7000-8000-00000000db10",
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    (stack, LiveSession { target, id, bearer })
}

#[tokio::test]
async fn same_mac_ordinary_is_parentless_and_the_owner_decides() {
    let (stack, starter) = stack_with_starter().await;
    let mac = &stack.mac_a;
    let ordinary = start(
        mac,
        &starter,
        mac,
        RequestedSessionKind::Ordinary,
        "019f0000-0000-7000-8000-00000000db11",
    )
    .await
    .expect("session creation");
    assert_ordinary(&stack, &ordinary, &starter).await;
    owner_decides(&stack, mac, &ordinary, 0xc1)
        .await
        .expect("owner approval");
    stack.close().await;
}

#[tokio::test]
async fn remote_ordinary_owns_a_helper_and_still_works_after_its_starter_ends() {
    let (stack, starter) = stack_with_starter().await;
    let mac = &stack.mac_b;
    let ordinary = start(
        &stack.mac_a,
        &starter,
        mac,
        RequestedSessionKind::Ordinary,
        "019f0000-0000-7000-8000-00000000db12",
    )
    .await
    .expect("session creation");
    assert_ordinary(&stack, &ordinary, &starter).await;
    owner_decides(&stack, mac, &ordinary, 0xc2)
        .await
        .expect("owner approval");

    let helper = start(
        mac,
        &ordinary,
        mac,
        RequestedSessionKind::Delegate,
        "019f0000-0000-7000-8000-00000000db13",
    )
    .await
    .expect("session creation");
    let tap = mac.prompt_tap();
    let request = raise_on_mac(mac, &helper.id, 0xc3).await;
    assert_eq!(
        destinations(&stack, &request).await,
        vec![vec![text("parent_session"), text(ordinary.id.as_str())]]
    );
    let notice = tap.next().await;
    assert_eq!(
        notice.session_id,
        String::from(ordinary.target.session_id.clone())
    );
    assert!(notice.text.contains(request.as_str()));
    notice.release().await;
    let decision = coordination_at(
        mac.mcp_addr,
        Some(&ordinary.bearer),
        "approval_decide",
        json!({"requestId":request,"answer":{"kind":"approval","optionId":1}}),
    )
    .await;
    assert_eq!(
        decision.returned().get("kind"),
        Some(&json!("savedDecision"))
    );
    assert_eq!(
        request_state(&stack, &request)
            .await
            .first()
            .and_then(|r| r.first()),
        Some(&text("ended"))
    );

    let calls = stack.mac_a.mac.system.central_calls();
    let link = calls.registered_link().expect("registered starter link");
    let ended = calls
        .call_on::<EndFleetSessionRpc>(
            &link,
            link.enrollment().organization_id.clone(),
            EndFleetSession {
                target: EndSessionTarget::CentralId {
                    session_id: starter.id.clone(),
                    attachment_generation: AttachmentGeneration::INITIAL,
                },
                cause: RouterEndCause::EndedForGood {},
            },
            stack.clock.monotonic_now().after(Duration::from_secs(5)),
        )
        .await;
    assert!(
        matches!(ended,CentralWorkOutcome::Answered(EndFleetSessionReply::Settled{central_session_id,..}) if central_session_id==starter.id)
    );
    assert_ordinary(&stack, &ordinary, &starter).await;
    let prompt = tool(
        mac,
        &ordinary,
        "conversation_prompt",
        json!({
            "operationId":"019f0000-0000-7000-8000-00000000db14",
            "target":ordinary.target,"requestedBy":ordinary.target,"message":{"kind":"humanUser","text":"still independent"}
        }),
    );
    let observe = async {
        let turn = tap.next().await;
        assert_eq!(
            turn.session_id,
            String::from(ordinary.target.session_id.clone())
        );
        assert!(turn.text.contains("still independent"));
        turn.release().await;
        FixtureResult::Ok(())
    };
    let (answer, ()) = tokio::try_join!(prompt, observe).expect("independent turn");
    assert_eq!(answer.get("kind"), Some(&json!("completed")), "{answer}");
    owner_decides(&stack, mac, &ordinary, 0xc4)
        .await
        .expect("owner approval");
    stack.close().await;
}
