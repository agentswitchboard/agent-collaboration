//! A signed-in person grants a lease, then a v7 machine arms it on the real link.
use super::{
    OWNER, Person, PersonApprovalRaceFixture, Result, SESSION_WORKSPACE, fresh_request_id,
    publish_person_floors,
};
use crate::approval_link_scenarios::{
    ApprovalLinkFixture, announce_mac_calls, bound_provider, central_call, heartbeat, provider_ask,
    raise, read_request, receive_decision, receive_frame, register_run, require_receipt,
    seeded_option, send_frame,
};
use crate::parent_approval_scenarios::CompetingApprovalFixture;
use approval_request_protocol::{
    ActivateApprovalLeaseAckReply, ActivateApprovalLeaseAckRequest, ActivateApprovalLeaseReply,
    ApprovalLeaseTargetKind, DecidedBy, Ending, ExpireApprovalLeaseReply,
    ExpireApprovalLeaseRequest, ProviderAnswer, Raise, RegisterRunReply,
};
use central_link_protocol::{
    DataFrame, LinkFrame, MAC_VOCABULARY_HEADER, MacCall, MacCallKind, MacCallReply,
    TypedCallResult,
    approval_rpc::{ActivateApprovalLeaseAckRpc, ExpireApprovalLeaseRpc},
};
use reqwest_websocket::{RequestBuilderExt, WebSocket};
use serde_json::{Value, json};

pub async fn check_approval_lease<F: PersonApprovalRaceFixture>(
    fixture: &F,
    client: &reqwest::Client,
    url: &str,
) -> Result<()>
where
    F::Link: CompetingApprovalFixture,
{
    let link = fixture.link();
    let target = link.target()?;
    let organization = &target.organization_id;
    let org = organization.as_str();
    let mut socket = client
        .get(url)
        .header(MAC_VOCABULARY_HEADER, "7")
        .bearer_auth(link.refresh().await?)
        .upgrade()
        .send()
        .await?
        .into_websocket()
        .await?;
    assert!(matches!(
        receive_frame(&mut socket).await?,
        LinkFrame::Data(DataFrame::Welcome { .. })
    ));
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    announce_mac_calls(
        &mut socket,
        vec![
            MacCallKind::DeliverEnding,
            MacCallKind::ApprovalNotice,
            MacCallKind::ActivateApprovalLease,
            MacCallKind::ClearApprovalLease,
        ],
    )
    .await?;
    let provider = bound_provider(&mut socket, organization).await?;
    publish_person_floors(fixture, org).await?;
    let owner = Person::witnessing_owner(org, link.now_seconds())?;
    let mut web = fixture.connect_person(&owner).await?;
    web.join_as_owner(org, SESSION_WORKSPACE).await?;
    let mut grant = json!({"operationId":fresh_request_id(link.now_seconds())?,
        "durationPreset":"1h","target":{"kind":"workspaceRoot","workspaceId":SESSION_WORKSPACE}});
    fixture.lease_cost(None).await?;
    let receipt: Value = serde_json::from_slice(
        &web.call("grantApprovalLease", org, &grant)
            .await?
            .answer()?,
    )?;
    assert_eq!(
        receipt.pointer("/kind").ok_or("missing receipt field")?,
        "granted"
    );
    assert_eq!(
        receipt
            .pointer("/lease/state")
            .ok_or("missing receipt field")?,
        "pendingActivation"
    );
    fixture.lease_cost(Some("GrantApprovalLease")).await?;
    let id = receipt
        .pointer("/lease/approvalGrantLeaseId")
        .ok_or("missing receipt field")?
        .as_str()
        .ok_or("no lease id")?;
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = receive_frame(&mut socket).await?
    else {
        return Err("expected activation".into());
    };
    let MacCall::ActivateApprovalLease(activation) = *request else {
        return Err("expected activation".into());
    };
    assert_eq!(activation.target, target);
    assert_eq!(activation.body.approval_grant_lease_id.as_str(), id);
    assert_eq!(activation.body.router_run, target.router_run);
    assert_eq!(activation.body.remaining_ms, 3_600_000);
    // Lose the entire first call without disconnecting. The retry must use the
    // same run and lease, a fresh correlation, and only the remaining lifetime.
    link.advance(5).await?;
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id: retry,
        request,
    }) = receive_frame(&mut socket).await?
    else {
        return Err("missing activation retry".into());
    };
    let MacCall::ActivateApprovalLease(retried) = *request else {
        return Err("expected activation on the same socket".into());
    };
    assert_ne!(retry, correlation_id);
    assert_eq!(retried.target, target);
    assert_eq!(
        retried.body.approval_grant_lease_id,
        activation.body.approval_grant_lease_id
    );
    assert_eq!(retried.body.router_run, activation.body.router_run);
    assert_eq!(retried.body.remaining_ms, 3_595_000);
    assert_eq!(
        retried.body.hard_expires_at,
        activation.body.hard_expires_at
    );
    let correlation_id = retry;
    let result = TypedCallResult::Answered {
        reply: MacCallReply::activate_lease(
            target.clone(),
            ActivateApprovalLeaseReply::Accepted {},
        ),
    };
    send_frame(
        &mut socket,
        LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id,
            result: Box::new(result),
        }),
    )
    .await?;
    let before = provider_ask(&target.router_run, &provider, 41)?;
    require_receipt(raise(&mut socket, organization, before.clone()).await?)?;
    fixture.lease_cost(None).await?;
    assert_eq!(
        central_call::<ActivateApprovalLeaseAckRpc>(
            &mut socket,
            organization,
            ActivateApprovalLeaseAckRequest {
                approval_grant_lease_id: id.parse()?,
                router_run: target.router_run.clone(),
            }
        )
        .await?,
        TypedCallResult::Answered {
            reply: ActivateApprovalLeaseAckReply::Armed {}
        }
    );
    fixture.lease_cost(Some("ActivateApprovalLeaseAck")).await?;
    let wrong = ExpireApprovalLeaseRequest {
        approval_grant_lease_id: id.parse()?,
        router_run: "019f0000-0000-7000-8000-000000005491".parse()?,
    };
    assert_eq!(
        central_call::<ExpireApprovalLeaseRpc>(&mut socket, organization, wrong).await?,
        TypedCallResult::Answered {
            reply: ExpireApprovalLeaseReply::WrongRun {}
        }
    );
    heartbeat(&mut socket).await?;
    link.reopen_after_clock_rollback().await?;
    let replay: Value = serde_json::from_slice(
        &web.call("grantApprovalLease", org, &grant)
            .await?
            .answer()?,
    )?;
    assert_eq!(receipt, replay);
    *grant
        .get_mut("durationPreset")
        .ok_or("missing durationPreset")? = json!("8h");
    let conflict: Value = serde_json::from_slice(
        &web.call("grantApprovalLease", org, &grant)
            .await?
            .answer()?,
    )?;
    assert_eq!(
        conflict.pointer("/kind").ok_or("missing conflict field")?,
        "operationConflict"
    );
    require_receipt(raise(&mut socket, organization, before.clone()).await?)?;
    assert_eq!(
        read_request(link, &before).await?,
        [
            central_storage::SqlValue::Text("waiting".into()),
            central_storage::SqlValue::Null
        ]
    );
    let after = provider_ask(&target.router_run, &provider, 42)?;
    fixture.lease_cost(None).await?;
    require_receipt(raise(&mut socket, organization, after.clone()).await?)?;
    fixture.lease_cost(Some("Raise")).await?;
    receive_decision(
        link,
        &mut socket,
        target.clone(),
        &after,
        Ending::Decided {
            answer: ProviderAnswer::Approval {
                option_id: seeded_option()?,
            },
            by: DecidedBy::ApprovalLease {
                approval_grant_lease_id: id.parse()?,
                issuer_person_id: OWNER.parse()?,
                target_kind: ApprovalLeaseTargetKind::WorkspaceRoot,
            },
        },
    )
    .await?;
    let tool = approval_request_protocol::ToolRequestOffer::new(
        approval_request_protocol::ToolRequestOfferFields {
            title: "Provider tool".into(),
            tool: Some("write".into()),
            kind: approval_request_protocol::ToolKind::Edit,
            input: approval_request_protocol::ToolInput::NotReported {},
            changes: vec![],
            texts: vec![],
            locations: vec![],
            attachments: vec![],
            options: approval_request_protocol::OfferedOptions::new(vec![
                approval_request_protocol::OfferedOption {
                    id: seeded_option()?,
                    label: approval_request_protocol::Label::new("Allow once")?,
                    effect: approval_request_protocol::OptionEffect::Allow,
                    lasts: approval_request_protocol::OptionLifetime::ThisRequest {},
                },
            ])?,
        },
    )?;
    let tool_request = Raise::ToolRequest {
        holder: approval_request_protocol::ProviderHolder {
            router_run: target.router_run.clone(),
            session_id: provider.clone(),
        },
        request_id: fresh_request_id(link.now_seconds())?.parse()?,
        offer: tool,
    };
    require_receipt(raise(&mut socket, organization, tool_request.clone()).await?)?;
    receive_decision(
        link,
        &mut socket,
        target.clone(),
        &tool_request,
        Ending::Decided {
            answer: ProviderAnswer::Approval {
                option_id: seeded_option()?,
            },
            by: DecidedBy::ApprovalLease {
                approval_grant_lease_id: id.parse()?,
                issuer_person_id: OWNER.parse()?,
                target_kind: ApprovalLeaseTargetKind::WorkspaceRoot,
            },
        },
    )
    .await?;
    check_human_only_tool(fixture, org).await?;
    fixture.lease_cost(None).await?;
    let page: Value = serde_json::from_slice(
        &web.call(
            "listApprovalLeases",
            org,
            &json!({
                "workspaceId":SESSION_WORKSPACE,"includeEnded":false,"limit":10,"cursor":null
            }),
        )
        .await?
        .answer()?,
    )?;
    fixture.lease_cost(Some("ListApprovalLeases")).await?;
    assert_eq!(
        page.pointer("/items/0/approvalGrantLeaseId")
            .ok_or("missing page field")?,
        id
    );
    assert_eq!(
        page.pointer("/items/0/state").ok_or("missing page field")?,
        "active"
    );
    assert_eq!(
        page.pointer("/items/0/armedRunCount")
            .ok_or("missing page field")?,
        1
    );
    // Retain the same run and its armed row across a physical socket replacement.
    drop(socket);
    for (version, activate, clear, ordinal) in [
        ("6", false, false, 43),
        ("6", true, false, 46),
        ("6", true, true, 49),
        ("7", false, false, 44),
        ("7", true, false, 47),
        ("7", false, true, 48),
    ] {
        let mut older = client
            .get(url)
            .header(MAC_VOCABULARY_HEADER, version)
            .bearer_auth(link.refresh().await?)
            .upgrade()
            .send()
            .await?
            .into_websocket()
            .await?;
        assert!(matches!(
            receive_frame(&mut older).await?,
            LinkFrame::Data(DataFrame::Welcome { .. })
        ));
        assert_eq!(
            register_run(&mut older, organization, &target.router_run).await?,
            RegisterRunReply::Registered {}
        );
        let mut calls = vec![MacCallKind::DeliverEnding, MacCallKind::ApprovalNotice];
        if activate {
            calls.push(MacCallKind::ActivateApprovalLease);
        }
        if clear {
            calls.push(MacCallKind::ClearApprovalLease);
        }
        announce_mac_calls(&mut older, calls).await?;
        let pending = provider_ask(&target.router_run, &provider, ordinal)?;
        require_receipt(raise(&mut older, organization, pending.clone()).await?)?;
        assert_eq!(
            read_request(link, &pending).await?,
            [
                central_storage::SqlValue::Text("waiting".into()),
                central_storage::SqlValue::Null
            ]
        );
    }
    let mut socket = client
        .get(url)
        .header(MAC_VOCABULARY_HEADER, "7")
        .bearer_auth(link.refresh().await?)
        .upgrade()
        .send()
        .await?
        .into_websocket()
        .await?;
    assert!(matches!(
        receive_frame(&mut socket).await?,
        LinkFrame::Data(DataFrame::Welcome { .. })
    ));
    assert_eq!(
        register_run(&mut socket, organization, &target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    announce_mac_calls(
        &mut socket,
        vec![
            MacCallKind::DeliverEnding,
            MacCallKind::ApprovalNotice,
            MacCallKind::ActivateApprovalLease,
            MacCallKind::ClearApprovalLease,
        ],
    )
    .await?;
    heartbeat(&mut socket).await?;
    let revoke =
        json!({"operationId":fresh_request_id(link.now_seconds())?,"approvalGrantLeaseId":id});
    fixture.lease_cost(None).await?;
    let revoked: Value = serde_json::from_slice(
        &web.call("revokeApprovalLease", org, &revoke)
            .await?
            .answer()?,
    )?;
    fixture.lease_cost(Some("RevokeApprovalLease")).await?;
    assert_eq!(
        revoked
            .pointer("/lease/state")
            .ok_or("missing revoked field")?,
        "revoked"
    );
    let again: Value = serde_json::from_slice(
        &web.call("revokeApprovalLease", org, &revoke)
            .await?
            .answer()?,
    )?;
    assert_eq!(revoked, again);
    let LinkFrame::Data(DataFrame::CallMac {
        request,
        correlation_id,
    }) = receive_frame(&mut socket).await?
    else {
        return Err("expected clear".into());
    };
    let MacCall::ClearApprovalLease(clear) = *request else {
        return Err("expected lease clear".into());
    };
    assert_eq!(clear.body.approval_grant_lease_id.as_str(), id);
    let result = TypedCallResult::Answered {
        reply: MacCallReply::clear_lease(
            target.clone(),
            approval_request_protocol::ClearApprovalLeaseReply::Cleared {},
        ),
    };
    send_frame(
        &mut socket,
        LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id,
            result: Box::new(result),
        }),
    )
    .await?;
    check_parent_lease(link, client, url, &mut socket, &mut web).await?;
    Ok(())
}

async fn check_human_only_tool(fixture: &impl PersonApprovalRaceFixture, org: &str) -> Result<()> {
    use crate::signin_fixtures as signed;
    use central_storage::{SqlValue, Statement};
    let link = fixture.link();
    let owner = || SqlValue::Text(OWNER.to_owned());
    let workspace = || SqlValue::Text(SESSION_WORKSPACE.to_owned());
    for (sql,args) in [
        (r#"INSERT INTO mcp_connector_catalog(connector_id,scope_kind,display_name,endpoint_url,backend_kind,auth_mode,default_tool_rules_json,tool_descriptors_json,tool_schema_revision,catalog_revision,state,registered_by_person_id,created_at,updated_at)
          VALUES ('019f0000-0000-7000-8000-00000000c7a6','org','Docs','https://docs.example.invalid/mcp','remote_mcp','no_auth','{"defaultMode":"ask","perTool":{}}',
          '[{"toolName":"write","schemaRevision":1,"inputSchema":{},"requiredScopes":[]}]',
          1,1,'registered',?,'2030-03-17T17:46:40.000Z','2030-03-17T17:46:40.000Z')"#, vec![owner()]),
        ("INSERT INTO workspace_mcp_attachments(attachment_id,workspace_id,connector_id,binding_kind,workspace_manager_ceiling,subject_policy,attachment_alias,loading_mode,state,attachment_revision,workspace_policy_revision,attached_by_person_id,created_at,updated_at)
          VALUES ('019f0000-0000-7000-8000-00000000c7a7',?,'019f0000-0000-7000-8000-00000000c7a6','no_auth','allow','all_members_and_machines','docs','direct','enabled',1,1,?,'2030-03-17T17:46:40.000Z','2030-03-17T17:46:40.000Z')", vec![workspace(), owner()]),
        ("INSERT INTO workspace_tool_rules(rule_id,workspace_id,attachment_id,tool_name,override_source,reviewed_tool_schema_revision,updated_by_person_id,created_at,updated_at)
          VALUES ('019f0000-0000-7000-8000-00000000c7a9',?,'019f0000-0000-7000-8000-00000000c7a7','write','inherit',1,?,'2030-03-17T17:46:40.000Z','2030-03-17T17:46:40.000Z')", vec![workspace(), owner()]),
    ] {
        link.fixture_write(Statement{sql,args}).await?;
    }
    let now = link.now_seconds();
    let claims = json!({
        "iss":signed::ISSUER,"aud":"switchboard-mcp-portal","token_profile":"mcp-portal-caller",
        "sub":format!("person:{OWNER}"),"jti":fresh_request_id(now)?,"iat":now,"exp":now+300,
        "organization_id":org,"workspace_id":SESSION_WORKSPACE,"caller":{"kind":"person","person_id":OWNER},
    });
    let mut header = signed::stamp_header();
    *header.get_mut("typ").ok_or("missing typ")? = json!("at+jwt");
    let token = signed::sign(&header, &claims, 7)?;
    let (status,bytes)=fixture.post_private(central_link_protocol::mcp_control_plane_rpc::MCP_PORTAL_ROUTE,&json!({
        "organizationId":org,"call":{"operation":"evaluateAndStart","workspaceId":SESSION_WORKSPACE,
            "callerToken":token,"exposedToolName":"docs__write","arguments":{"body":"test"},"operationKey":null}
    }),vec![]).await?;
    assert_eq!(status, 200);
    let result: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(
        result.pointer("/result").ok_or("missing result field")?,
        "pending"
    );
    let approval_id = result
        .pointer("/approvalId")
        .ok_or("missing result field")?
        .as_str()
        .ok_or("missing approval id")?;
    let rows=link.read(Statement{sql:"SELECT state FROM durable_action_approvals WHERE approval_id=? AND workspace_id=? AND kind='mcp_tool_call'",
        args:vec![SqlValue::Text(approval_id.to_owned()),workspace()]}).await?;
    assert_eq!(rows.rows, [[SqlValue::Text("pending".into())]]);
    Ok(())
}

async fn check_parent_lease(
    link: &impl CompetingApprovalFixture,
    client: &reqwest::Client,
    url: &str,
    child_socket: &mut WebSocket,
    web: &mut super::PersonApprovalSocket,
) -> Result<()> {
    use crate::{
        approval_provider_scenarios::create_bound,
        parent_approval_scenarios::{
            SessionProof, acknowledge_notice, answered, call, seed_delegate_edge,
        },
    };
    use approval_request_protocol::{
        ApprovalDestination, ApprovalNoticeReply, PassOnApprovalReply, PassOnApprovalRequest,
    };
    use central_link_protocol::approval_rpc::PassOnApprovalForSessionRpc;

    let child_target = link.target()?;
    let organization = &child_target.organization_id;
    let (mut parent_target, initial) = link.connect_competing_machine().await?;
    drop(initial);
    parent_target.router_run = fresh_request_id(link.now_seconds())?.parse()?;
    let mut parent_socket = client
        .get(url)
        .header(MAC_VOCABULARY_HEADER, "7")
        .bearer_auth(link.refresh_competing_machine(&parent_target).await?)
        .upgrade()
        .send()
        .await?
        .into_websocket()
        .await?;
    assert!(
        matches!(receive_frame(&mut parent_socket).await?,LinkFrame::Data(DataFrame::Welcome{machine_id,..}) if machine_id==parent_target.machine_id)
    );
    assert_eq!(
        register_run(&mut parent_socket, organization, &parent_target.router_run).await?,
        RegisterRunReply::Registered {}
    );
    announce_mac_calls(
        &mut parent_socket,
        vec![
            MacCallKind::DeliverEnding,
            MacCallKind::ApprovalNotice,
            MacCallKind::ActivateApprovalLease,
            MacCallKind::ClearApprovalLease,
        ],
    )
    .await?;
    let (session_id, secret) = create_bound(&mut parent_socket, organization, 0x31, None).await?;
    let parent = SessionProof { session_id, secret };
    let (child, _) = create_bound(child_socket, organization, 0x32, None).await?;
    seed_delegate_edge(link, &child, &parent.session_id).await?;
    let grant = json!({"target":{"kind":"topSession","sessionId":parent.session_id,"workspaceId":SESSION_WORKSPACE},
        "durationPreset":"8h","operationId":fresh_request_id(link.now_seconds())?});
    let receipt: Value = serde_json::from_slice(
        &web.call("grantApprovalLease", organization.as_str(), &grant)
            .await?
            .answer()?,
    )?;
    assert_eq!(
        receipt.pointer("/kind").ok_or("missing receipt field")?,
        "granted"
    );
    let id = receipt
        .pointer("/lease/approvalGrantLeaseId")
        .ok_or("missing receipt field")?
        .as_str()
        .ok_or("no parent lease")?;
    let LinkFrame::Data(DataFrame::CallMac {
        request,
        correlation_id,
    }) = receive_frame(&mut parent_socket).await?
    else {
        return Err("no parent activation".into());
    };
    let MacCall::ActivateApprovalLease(arm) = *request else {
        return Err("wrong activation call".into());
    };
    assert_eq!(arm.target, parent_target);
    assert_eq!(arm.body.approval_grant_lease_id.as_str(), id);
    let result = TypedCallResult::Answered {
        reply: MacCallReply::activate_lease(
            parent_target.clone(),
            ActivateApprovalLeaseReply::Accepted {},
        ),
    };
    send_frame(
        &mut parent_socket,
        LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id,
            result: Box::new(result),
        }),
    )
    .await?;
    assert_eq!(
        central_call::<ActivateApprovalLeaseAckRpc>(
            &mut parent_socket,
            organization,
            ActivateApprovalLeaseAckRequest {
                approval_grant_lease_id: id.parse()?,
                router_run: parent_target.router_run.clone(),
            }
        )
        .await?,
        TypedCallResult::Answered {
            reply: ActivateApprovalLeaseAckReply::Armed {}
        }
    );
    let ask = provider_ask(&child_target.router_run, &child, 45)?;
    require_receipt(raise(child_socket, organization, ask.clone()).await?)?;
    acknowledge_notice(
        &mut parent_socket,
        &parent_target,
        &parent.session_id,
        ask.request_id(),
        ApprovalNoticeReply::Received {},
    )
    .await?;
    assert_eq!(
        read_request(link, &ask).await?,
        [
            central_storage::SqlValue::Text("waiting".into()),
            central_storage::SqlValue::Null
        ]
    );
    let pass = parent.request(PassOnApprovalRequest {
        request_id: ask.request_id().clone(),
        operation_id: fresh_request_id(link.now_seconds())?.parse()?,
    });
    let actor = DecidedBy::ApprovalLease {
        approval_grant_lease_id: id.parse()?,
        issuer_person_id: OWNER.parse()?,
        target_kind: ApprovalLeaseTargetKind::TopSession,
    };
    let reply = answered(
        call::<PassOnApprovalForSessionRpc>(&mut parent_socket, organization, pass.clone()).await?,
    )?;
    assert!(
        matches!(&reply,PassOnApprovalReply::PassedOnAndDecided{to:ApprovalDestination::People{},by,..} if by==&actor)
    );
    assert_eq!(
        reply,
        answered(
            call::<PassOnApprovalForSessionRpc>(&mut parent_socket, organization, pass).await?
        )?
    );
    receive_decision(
        link,
        child_socket,
        child_target.clone(),
        &ask,
        Ending::Decided {
            answer: ProviderAnswer::Approval {
                option_id: seeded_option()?,
            },
            by: actor,
        },
    )
    .await
}
