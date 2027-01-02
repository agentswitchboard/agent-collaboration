//! The client-type approval policy, consulted on every frame a person socket sends.
use super::{PersonClientType, PersonFrame, PersonSocketAttachment, dispatch};
use serde_json::{Value, json};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000f001";

fn attachment(client: PersonClientType) -> PersonSocketAttachment {
    serde_json::from_value(json!({
        "connectionId": "019f0000-0000-7000-8000-00000000f002",
        "clientType": client,
        "personId": "019f0000-0000-7000-8000-00000000f003",
        "sessionId": "019f0000-0000-7000-8000-00000000f004",
        "organizationId": ORGANIZATION,
        "permissions": ["organization:view", "approval:decide"],
        "authorizationSnapshotAtMs": 1_000,
        "authorizationSnapshotValidUntilMs": 2_000,
        "personRevision": 1,
        "organizationRevision": 1,
        "sessionExpiresAtMs": 3_000,
        "secondFactor": null,
    }))
    .unwrap()
}

fn call(serial: u8, call: &str, body: Value) -> String {
    json!({"kind":"callCentral","correlationId":format!("019f0000-0000-7000-8000-0000000000{serial:02x}"),
        "request":{"call":call,"envelope":{"target":ORGANIZATION,"body":body}}})
    .to_string()
}

fn approval_calls() -> [String; 3] {
    [
        call(1, "listPersonApprovals", json!({"filter":"waiting"})),
        call(
            2,
            "readPersonApproval",
            json!({"requestId":"019f0000-0000-7000-8000-00000000f005"}),
        ),
        call(
            4,
            "decidePersonApproval",
            json!({
                "requestId":"019f0000-0000-7000-8000-00000000f005",
                "operationId":"019f0000-0000-7000-8000-00000000f006",
                "answer":{"kind":"approval","optionId":1}
            }),
        ),
    ]
}

#[test]
fn approval_lease_management_is_web_only_and_organization_bound() {
    use central_link_protocol::{DataFrame, LinkCallRefusal, LinkFrame, TypedCallResult};
    let web = attachment(PersonClientType::Web);
    let cli = attachment(PersonClientType::Cli);
    let mut pinned = serde_json::to_value(attachment(PersonClientType::TuiGateway)).unwrap();
    pinned["targetMachineId"] = json!("019f0000-0000-7000-8000-00000000e002");
    let gateway = serde_json::from_value(pinned).unwrap();
    let workspace = "019f0000-0000-7000-8000-00000000f007";
    let operation = "019f0000-0000-7000-8000-00000000f008";
    let lease = "019f0000-0000-7000-8000-00000000f009";
    for text in [
        call(
            15,
            "grantApprovalLease",
            json!({"target":{"kind":"workspaceRoot","workspaceId":workspace},"durationPreset":"1h","operationId":operation}),
        ),
        call(
            16,
            "revokeApprovalLease",
            json!({"approvalGrantLeaseId":lease,"operationId":operation}),
        ),
        call(
            17,
            "listApprovalLeases",
            json!({"workspaceId":workspace,"includeEnded":false,"cursor":null,"limit":10}),
        ),
    ] {
        assert!(matches!(
            dispatch(&web, &text),
            PersonFrame::Approval {
                operation: fleet_signin::approval_person_commands::ApprovalPersonOperation::Lease(
                    _
                ),
                ..
            }
        ));
        for (connection, frame, expected) in [
            (&cli, text.clone(), LinkCallRefusal::NotPermitted),
            (&gateway, text.clone(), LinkCallRefusal::NotPermitted),
            (
                &web,
                text.replace(ORGANIZATION, workspace),
                LinkCallRefusal::WrongTarget,
            ),
        ] {
            let PersonFrame::Reply(reply) = dispatch(connection, &frame) else {
                panic!("expected refusal")
            };
            assert!(
                matches!(reply.as_slice(), [LinkFrame::Data(DataFrame::CentralCallReply { result, .. })]
                if matches!(result.as_ref(), TypedCallResult::Refused { reason } if reason == &expected))
            );
        }
    }
}

fn admin_call() -> String {
    call(
        3,
        "lookupOrganizationWorkspace",
        json!({"workspaceId":"019f0000-0000-7000-8000-00000000f006"}),
    )
}

/// Approvals/D1, D5: both client routes carry approval frames, on every
/// frame, and both carry the organization calls.
#[test]
fn both_client_routes_carry_approval_and_admin_frames_on_every_frame() {
    assert!(PersonClientType::Web.allows_approval());
    assert!(PersonClientType::Cli.allows_approval());
    for client in [PersonClientType::Web, PersonClientType::Cli] {
        let connection = attachment(client);
        for text in approval_calls()
            .into_iter()
            .chain([admin_call()])
            .chain(approval_calls())
        {
            let frame = dispatch(&connection, &text);
            if text.contains("lookupOrganizationWorkspace") {
                assert!(
                    matches!(frame, PersonFrame::LookupWorkspace { .. }),
                    "{client:?}"
                );
            } else {
                assert!(
                    matches!(frame, PersonFrame::Approval { .. }),
                    "{client:?} {text}"
                );
            }
        }
    }
}

/// R57: a person's session list reaches Central from either client route;
/// another organization's list is refused before any read, and a Router's
/// title update sent on a person socket is a wrong target.
#[test]
fn person_session_list_dispatches_on_both_routes_and_title_updates_do_not() {
    use central_link_protocol::{DataFrame, LinkCallRefusal, LinkFrame, TypedCallResult};
    let other_organization = json!({"kind":"callCentral","correlationId":"019f0000-0000-7000-8000-0000000000a2",
        "request":{"call":"listPersonSessions","envelope":{"target":"019f0000-0000-7000-8000-00000000f0ff","body":{}}}})
    .to_string();
    let title_update = call(
        3,
        "updateSessionTitle",
        json!({"sessionId":"019f0000-0000-7000-8000-00000000f007","attachmentGeneration":1,"titleSeq":1,"title":"t"}),
    );
    let refused = |frame: PersonFrame, expected: LinkCallRefusal| {
        matches!(
            frame,
            PersonFrame::Reply(ref frames)
                if matches!(
                    frames.as_slice(),
                    [LinkFrame::Data(DataFrame::CentralCallReply { result, .. })]
                        if matches!(result.as_ref(), TypedCallResult::Refused { reason } if *reason == expected)
                )
        )
    };
    for client in [PersonClientType::Web, PersonClientType::Cli] {
        let connection = attachment(client);
        let listed = dispatch(
            &connection,
            &call(
                1,
                "listPersonSessions",
                json!({"titleContains":"ship","limit":5}),
            ),
        );
        assert!(
            matches!(listed, PersonFrame::ListSessions { ref request, .. }
                if request.body.limit.get() == 5),
            "{client:?}"
        );
        assert!(
            refused(
                dispatch(&connection, &other_organization),
                LinkCallRefusal::WrongTarget
            ),
            "{client:?}"
        );
        assert!(
            refused(
                dispatch(&connection, &title_update),
                LinkCallRefusal::WrongTarget
            ),
            "{client:?}"
        );
    }
}

/// DEL-BN-1: the five Board and nudge calls reach Central as Board frames
/// from either client route, each still naming its own call; another
/// organization's call is refused as a wrong target before any read.
#[test]
fn board_and_nudge_calls_dispatch_on_both_routes_and_refuse_other_organizations() {
    use super::PersonBoardCall;
    use central_link_protocol::{DataFrame, LinkCallRefusal, LinkFrame, TypedCallResult};
    let workspace = "019f0000-0000-7000-8000-00000000f030";
    let thread = "019f0000-0000-7000-8000-00000000f031";
    let operation = "019f0000-0000-7000-8000-00000000f032";
    let calls = [
        (
            "listWorkspaceThreads",
            json!({"operationId":operation,"workspaceId":workspace,"limit":10}),
        ),
        (
            "listThreadPosts",
            json!({"operationId":operation,"workspaceId":workspace,"threadId":thread,"limit":10}),
        ),
        (
            "postToThread",
            json!({"operationId":operation,"workspaceId":workspace,"threadId":thread,"body":"hi","addressees":[]}),
        ),
        (
            "fetchPersonInbox",
            json!({"operationId":operation,"workspaceId":null,"limit":10}),
        ),
        (
            "sendPersonDirectNudge",
            json!({"operationId":operation,"workspaceId":workspace,"targetMachineId":"019f0000-0000-7000-8000-00000000f033","targetSessionId":"s-1","body":"hi"}),
        ),
    ];
    for client in [PersonClientType::Web, PersonClientType::Cli] {
        let connection = attachment(client);
        for (serial, (name, body)) in (0x40_u8..).zip(calls.iter()) {
            let dispatched = dispatch(&connection, &call(serial, name, body.clone()));
            let named = match &dispatched {
                PersonFrame::Board { call, .. } => match call {
                    PersonBoardCall::ListWorkspaceThreads(_) => "listWorkspaceThreads",
                    PersonBoardCall::ListThreadPosts(_) => "listThreadPosts",
                    PersonBoardCall::PostToThread(_) => "postToThread",
                    PersonBoardCall::FetchPersonInbox(_) => "fetchPersonInbox",
                    PersonBoardCall::SendPersonDirectNudge(_) => "sendPersonDirectNudge",
                },
                _ => "not a board frame",
            };
            assert_eq!(named, *name, "{client:?}");
            let other_organization = json!({"kind":"callCentral","correlationId":"019f0000-0000-7000-8000-0000000000a3",
                "request":{"call":name,"envelope":{"target":"019f0000-0000-7000-8000-00000000f0ff","body":body}}})
            .to_string();
            assert!(
                matches!(
                    dispatch(&connection, &other_organization),
                    PersonFrame::Reply(ref frames)
                        if matches!(
                            frames.as_slice(),
                            [LinkFrame::Data(DataFrame::CentralCallReply { result, .. })]
                                if matches!(result.as_ref(), TypedCallResult::Refused { reason: LinkCallRefusal::WrongTarget })
                        )
                ),
                "{client:?} {name}"
            );
        }
    }
}

#[test]
fn workspace_collaboration_call_dispatches_on_both_client_routes() {
    use central_link_protocol::{
        CentralLinkRpc, DataFrame, FrameDirection, LinkFrame, encode_text,
        person_link_rpc::{WorkspaceCollaborationOperation, WorkspaceCollaborationRpc},
    };
    use fleet_rpc::Envelope;
    let frame = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: "019f0000-0000-7000-8000-00000000f010".parse().unwrap(),
        request: Box::new(WorkspaceCollaborationRpc::request(Envelope {
            target: ORGANIZATION.to_owned().try_into().unwrap(),
            body: WorkspaceCollaborationOperation::Propose {
                request_id: "019f0000-0000-7000-8000-00000000f011".parse().unwrap(),
                proposing_workspace_id: "019f0000-0000-7000-8000-00000000f012".parse().unwrap(),
                peer_workspace_id: "019f0000-0000-7000-8000-00000000f013".parse().unwrap(),
            },
        })),
    });
    let text = encode_text(&frame, FrameDirection::ToCentral).unwrap();
    for client in [PersonClientType::Web, PersonClientType::Cli] {
        let connection = attachment(client);
        let dispatched = dispatch(&connection, &text);
        assert!(
            matches!(dispatched, PersonFrame::WorkspaceCollaboration { .. }),
            "expected WorkspaceCollaboration frame for {client:?} on {text}"
        );
    }
}

#[test]
fn workspace_bot_call_dispatches_on_both_client_routes_and_refuses_retired_discriminant() {
    use central_link_protocol::{
        CentralLinkRpc, DataFrame, FrameDirection, LinkCallRefusal, LinkFrame, TypedCallResult,
        encode_text,
        person_link_rpc::{BotHarnessSubmission, WorkspaceBotOperation, WorkspaceBotRpc},
    };
    use fleet_rpc::Envelope;
    let correlation_id: central_link_protocol::CorrelationId =
        "019f0000-0000-7000-8000-00000000f020".parse().unwrap();
    let frame = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation_id.clone(),
        request: Box::new(WorkspaceBotRpc::request(Envelope {
            target: ORGANIZATION.to_owned().try_into().unwrap(),
            body: WorkspaceBotOperation::RegisterBot {
                request_id: "019f0000-0000-7000-8000-00000000f021".parse().unwrap(),
                home_workspaces: vec!["019f0000-0000-7000-8000-00000000f022".parse().unwrap()],
                display_name: "Ops Bot".to_owned().try_into().unwrap(),
                harness_kind: BotHarnessSubmission::PiDurable,
            },
        })),
    });
    let text = encode_text(&frame, FrameDirection::ToCentral).unwrap();
    let mut retired_wire: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(retired_wire["request"]["call"], "workspaceBot");
    retired_wire["request"]["call"] = json!("switchboardBot");
    let retired_text = retired_wire.to_string();

    for client in [PersonClientType::Web, PersonClientType::Cli] {
        let connection = attachment(client);
        let dispatched = dispatch(&connection, &text);
        assert!(
            matches!(dispatched, PersonFrame::WorkspaceBot { .. }),
            "expected WorkspaceBot frame for {client:?} on {text}"
        );
        let retired = dispatch(&connection, &retired_text);
        assert!(
            matches!(
                retired,
                PersonFrame::Reply(ref frames)
                    if matches!(
                        frames.as_slice(),
                        [LinkFrame::Data(DataFrame::CentralCallReply {
                            correlation_id: got_corr,
                            result,
                        })]
                        if got_corr == &correlation_id
                            && matches!(
                                result.as_ref(),
                                TypedCallResult::Refused {
                                    reason: LinkCallRefusal::UnknownCall,
                                }
                            )
                    )
            ),
            "retired switchboardBot call must refuse as UnknownCall for {client:?}"
        );
    }
}

/// DEL-MP-1a: an MCP call reaches Central on both client routes with its
/// operation intact; another organization's is refused before any read.
#[test]
fn mcp_person_calls_dispatch_on_both_routes_and_refuse_another_organization() {
    use central_link_protocol::mcp_control_plane_rpc::McpPersonOp;
    use central_link_protocol::{DataFrame, LinkCallRefusal, LinkFrame, TypedCallResult};
    let decide = json!({"operation":"decideMcpToolApproval",
        "operationId":"019f0000-0000-7000-8000-00000000f010",
        "approvalId":"019f0000-0000-7000-8000-00000000f011","decision":"approve"});
    let foreign = json!({"kind":"callCentral","correlationId":"019f0000-0000-7000-8000-0000000000b1",
        "request":{"call":"mcpPerson","envelope":{"target":"019f0000-0000-7000-8000-00000000f0ff","body":decide}}})
    .to_string();
    for client in [PersonClientType::Web, PersonClientType::Cli] {
        let connection = attachment(client);
        let frame = dispatch(&connection, &call(1, "mcpPerson", decide.clone()));
        assert!(
            matches!(frame, PersonFrame::McpPerson { ref request, .. }
                if matches!(request.body, McpPersonOp::DecideMcpToolApproval { .. })),
            "{client:?}"
        );
        let listed = dispatch(
            &connection,
            &call(2, "mcpPerson", json!({"operation":"listAccounts"})),
        );
        assert!(
            matches!(listed, PersonFrame::McpPerson { ref request, .. }
                if matches!(request.body, McpPersonOp::ListAccounts {})),
            "{client:?}"
        );
        assert!(
            matches!(
                dispatch(&connection, &foreign),
                PersonFrame::Reply(ref frames)
                    if matches!(
                        frames.as_slice(),
                        [LinkFrame::Data(DataFrame::CentralCallReply { result, .. })]
                            if matches!(result.as_ref(), TypedCallResult::Refused { reason: LinkCallRefusal::WrongTarget })
                    )
            ),
            "{client:?}"
        );
    }
}

/// An old `startAccountConnect` without `connectGrantToken` is still refused,
/// and only that form is told which field to send. Other undecodable frames,
/// a different operation missing a field, and a grant-carrying call with a
/// bad field keep the generic reason. The reason never repeats the frame.
#[test]
fn a_connect_without_its_grant_is_refused_with_the_field_to_send() {
    let connect = json!({"operation":"startAccountConnect",
        "operationId":"019f0000-0000-7000-8000-00000000f020",
        "connectorId":"019f0000-0000-7000-8000-00000000f021",
        "ownership":{"kind":"orgShared"},"reconnectAccountId":null});
    let mut granted = connect.clone();
    granted["connectGrantToken"] = json!("eyJ.secret.grant");
    granted["unexpected"] = json!(true);
    for client in [PersonClientType::Web, PersonClientType::Cli] {
        let connection = attachment(client);
        let reason = |text: &str| match dispatch(&connection, text) {
            PersonFrame::ProtocolViolation { reason } => reason,
            _ => panic!("dispatched {text}"),
        };
        assert_eq!(
            reason(&call(1, "mcpPerson", connect.clone())),
            "startAccountConnect requires connectGrantToken"
        );
        let mut complete = connect.clone();
        complete["connectGrantToken"] = json!("eyJ.secret.grant");
        assert!(matches!(
            dispatch(&connection, &call(4, "mcpPerson", complete)),
            PersonFrame::McpPerson { .. }
        ));
        for other in [
            "not json".to_owned(),
            call(2, "mcpPerson", granted.clone()),
            call(
                3,
                "mcpPerson",
                json!({"operation":"disconnectAccount",
                    "operationId":"019f0000-0000-7000-8000-00000000f022"}),
            ),
        ] {
            let refused = reason(&other);
            assert_eq!(refused, "unsupported person frame", "{other}");
            assert!(!refused.contains("secret"));
        }
    }
}

#[test]
fn gateway_keeps_person_scope_and_pins_only_machine_calls() {
    use central_link_protocol::{
        DataFrame, LinkCallRefusal, LinkFrame, TypedCallResult,
        ticket_authority_feed::TicketAuthorityRefusal,
    };
    let machine = "019f0000-0000-7000-8000-00000000e002";
    let other = "019f0000-0000-7000-8000-00000000e003";
    let missing = attachment(PersonClientType::TuiGateway);
    assert!(!missing.is_well_formed());
    let mut value = serde_json::to_value(&missing).unwrap();
    value["targetMachineId"] = json!(machine);
    let gateway: PersonSocketAttachment = serde_json::from_value(value).unwrap();
    assert!(gateway.is_well_formed());
    let blocked = |socket: &PersonSocketAttachment, text: &str| {
        let PersonFrame::Reply(frames) = dispatch(socket, text) else {
            return false;
        };
        matches!(frames.as_slice(), [LinkFrame::Data(DataFrame::CentralCallReply { result, .. })]
            if matches!(result.as_ref(), TypedCallResult::Refused { reason: LinkCallRefusal::NotPermitted }))
    };
    let list = call(1, "listPersonSessions", json!({}));
    assert!(blocked(&missing, &list));
    assert!(matches!(
        dispatch(&gateway, &list),
        PersonFrame::ListSessions { .. }
    ));
    for text in approval_calls() {
        assert!(blocked(&missing, &text));
        assert!(matches!(
            dispatch(&gateway, &text),
            PersonFrame::Approval { .. }
        ));
    }
    assert!(blocked(&gateway, &admin_call()));
    let ticket = |id: &str| {
        call(
            2,
            "issueMachineCapabilityTicket",
            json!({"machineId":id,"workspaceIds":null}),
        )
    };
    let create = |id: &str| {
        call(
            3,
            "createSession",
            json!({"operationId":machine,"targetMachineId":id,"agentProgram":"claude","workingDirectory":"/tmp/repo","access":"workspaceWrite","mode":"acceptEdits","delegate":false}),
        )
    };
    assert!(matches!(
        dispatch(&gateway, &ticket(machine)),
        PersonFrame::IssueMachineCapabilityTicket { .. }
    ));
    assert!(matches!(
        dispatch(&gateway, &create(machine)),
        PersonFrame::CreateSession { .. }
    ));
    assert!(blocked(&gateway, &ticket(other)));
    assert!(blocked(&gateway, &create(other)));
    let sub = json!({"kind":"subscribeTicketAuthority","syncId":other,"targetMachineId":machine})
        .to_string();
    assert!(
        matches!(dispatch(&gateway, &sub), PersonFrame::Reply(frames)
            if matches!(frames.as_slice(), [LinkFrame::Data(DataFrame::TicketAuthorityRefused(frame))]
                if frame.sync_id.as_str() == other && matches!(frame.reason, TicketAuthorityRefusal::NotPermitted {})))
    );
}

#[test]
fn organization_ticket_signing_keys_only_dispatch_for_web_and_this_organization() {
    use central_link_protocol::{DataFrame, LinkCallRefusal, LinkFrame, TypedCallResult};
    let text = call(
        12,
        "organizationTicketSigningKeys",
        json!({"operation":"list"}),
    );
    let web = attachment(PersonClientType::Web);
    assert!(matches!(
        dispatch(&web, &text),
        PersonFrame::OrganizationTicketSigningKeys { .. }
    ));
    let refused = |connection: &PersonSocketAttachment, frame: &str, expected: LinkCallRefusal| {
        let PersonFrame::Reply(reply) = dispatch(connection, frame) else {
            panic!("expected refusal")
        };
        assert!(
            matches!(reply.as_slice(),[LinkFrame::Data(DataFrame::CentralCallReply{result,..})] if matches!(result.as_ref(),TypedCallResult::Refused{reason} if reason==&expected))
        );
    };
    refused(
        &web,
        &text.replace(ORGANIZATION, "019f0000-0000-7000-8000-00000000f005"),
        LinkCallRefusal::WrongTarget,
    );
    refused(
        &attachment(PersonClientType::Cli),
        &text,
        LinkCallRefusal::NotPermitted,
    );
    let mut pinned = serde_json::to_value(attachment(PersonClientType::TuiGateway)).unwrap();
    pinned["targetMachineId"] = json!("019f0000-0000-7000-8000-00000000e002");
    let gateway = serde_json::from_value(pinned).unwrap();
    refused(&gateway, &text, LinkCallRefusal::NotPermitted);
}

#[test]
fn read_mcp_tool_arguments_respects_organization_gateway_and_approval_client_gate() {
    use super::gateway_policy::mcp_person_with_approval_gate;
    use central_link_protocol::mcp_control_plane_rpc::McpPersonOp;
    use central_link_protocol::{
        CorrelationId, DataFrame, LinkCallRefusal, LinkFrame, TypedCallResult,
    };
    use fleet_rpc::Envelope;

    let approval_id = "019f0000-0000-7000-8000-00000000f011";
    let read_args = json!({
        "operation": "readMcpToolArguments",
        "approvalId": approval_id,
        "fromByte": 0,
    });
    let frame_text = call(7, "mcpPerson", read_args.clone());
    let foreign = json!({
        "kind": "callCentral",
        "correlationId": "019f0000-0000-7000-8000-0000000000b7",
        "request": {
            "call": "mcpPerson",
            "envelope": {"target": "019f0000-0000-7000-8000-00000000f0ff", "body": read_args}
        }
    })
    .to_string();
    let assert_refused = |frame: PersonFrame, expected: LinkCallRefusal| {
        assert!(
            matches!(
                frame,
                PersonFrame::Reply(ref frames)
                    if matches!(
                        frames.as_slice(),
                        [LinkFrame::Data(DataFrame::CentralCallReply { result, .. })]
                            if matches!(result.as_ref(), TypedCallResult::Refused { reason } if *reason == expected)
                    )
            ),
            "expected {expected:?}"
        );
    };

    for client in [PersonClientType::Web, PersonClientType::Cli] {
        let connection = attachment(client);
        assert!(
            matches!(
                dispatch(&connection, &frame_text),
                PersonFrame::McpPerson { ref request, .. }
                    if matches!(request.body, McpPersonOp::ReadMcpToolArguments { from_byte: 0, .. })
            ),
            "{client:?}"
        );
        assert_refused(
            dispatch(&connection, &foreign),
            LinkCallRefusal::WrongTarget,
        );
    }

    let mut pinned = serde_json::to_value(attachment(PersonClientType::TuiGateway)).unwrap();
    pinned["targetMachineId"] = json!("019f0000-0000-7000-8000-00000000e002");
    let gateway: PersonSocketAttachment = serde_json::from_value(pinned).unwrap();
    assert_refused(
        dispatch(&gateway, &frame_text),
        LinkCallRefusal::NotPermitted,
    );

    // A client that may not decide approvals is refused for readMcpToolArguments
    // alongside the other approval calls, while non-approval reads still pass.
    let connection = attachment(PersonClientType::Web);
    let correlation: CorrelationId = "019f0000-0000-7000-8000-0000000000b8".parse().unwrap();
    let target = ORGANIZATION.to_owned().try_into().unwrap();
    let read_args_req = Envelope {
        target,
        body: McpPersonOp::ReadMcpToolArguments {
            approval_id: approval_id.parse().unwrap(),
            from_byte: 0,
        },
    };
    assert_refused(
        mcp_person_with_approval_gate(&connection, correlation.clone(), read_args_req, false),
        LinkCallRefusal::NotPermitted,
    );
    let list_accounts_req = Envelope {
        target: ORGANIZATION.to_owned().try_into().unwrap(),
        body: McpPersonOp::ListAccounts {},
    };
    assert!(matches!(
        mcp_person_with_approval_gate(&connection, correlation, list_accounts_req, false),
        PersonFrame::McpPerson { .. }
    ));
}

#[test]
fn live_subscriptions_are_web_only_and_filtered_before_acknowledgement() {
    use central_link_protocol::LiveTopic::{Approvals, Boards, Inbox, Machines, Workspaces};
    let subscribe = r#"{"kind":"subscribeChanges","topics":["workspaces","inbox","machines","boards","approvals","machines"]}"#;
    let web = attachment(PersonClientType::Web);
    let PersonFrame::SubscribeChanges { topics } = dispatch(&web, subscribe) else {
        panic!("subscription refused")
    };
    assert_eq!(
        super::granted_live_topics(&web, topics.clone()).topics(),
        [Approvals, Machines, Boards, Inbox, Workspaces]
    );
    let mut discover_only_value = serde_json::to_value(&web).unwrap();
    discover_only_value["permissions"] = json!(["workspace:discover"]);
    let discover_only: PersonSocketAttachment =
        serde_json::from_value(discover_only_value).unwrap();
    assert_eq!(
        super::granted_live_topics(&discover_only, topics.clone()).topics(),
        [Approvals, Workspaces]
    );
    let mut value = serde_json::to_value(&web).unwrap();
    value["permissions"] = json!([]);
    let restricted = serde_json::from_value(value).unwrap();
    assert_eq!(
        super::granted_live_topics(&restricted, topics).topics(),
        [Approvals]
    );
    assert!(super::granted_live_topics(&web, vec![]).is_empty());
    for client in [PersonClientType::Cli, PersonClientType::TuiGateway] {
        assert!(matches!(
            dispatch(&attachment(client), subscribe),
            PersonFrame::ProtocolViolation {
                reason: super::UNSUPPORTED_PERSON_FRAME
            }
        ));
    }
    for invalid in [
        r#"{"kind":"subscribeChanges","topics":["unknown"]}"#,
        r#"{"kind":"centralChanged","topics":[]}"#,
        r#"{"kind":"changesSubscribed","topics":[]}"#,
    ] {
        assert!(matches!(
            dispatch(&web, invalid),
            PersonFrame::ProtocolViolation {
                reason: super::UNSUPPORTED_PERSON_FRAME
            }
        ));
    }
}
