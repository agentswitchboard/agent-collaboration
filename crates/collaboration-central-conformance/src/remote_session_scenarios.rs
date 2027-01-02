//! The production V3 machine socket must be able to answer itself while a remote call is open.
use super::{
    CentralLinkRpc, CorrelationId, CreateRemoteSessionReply, CreateSessionRpc, DISTINCT_SERVICE_ID,
    DataFrame, Envelope, ExecuteCreateSessionReply, HarnessKind, LinkFrame, MacCall, MacCallKind,
    MachineId, OrganizationId, RegisterFleetSession, RegisterFleetSessionReply,
    RegisterFleetSessionRpc, RegisterMode, RemoteProviderEndpoint, Result, SESSION_WORKSPACE,
    SessionCreator, SessionKind, SessionRequestProof, TypedCallResult, WebSocket,
    announce_mac_calls, answer, call, parent_delegate_request, receive_frame, register_session,
    send_frame,
};
use crate::session_link_scenarios::read_reply;
use central_link_protocol::{
    MacCallReply,
    session_create_rpc::RemoteCreateCreator,
    session_remote_ops_rpc::{
        ControlRemoteSession, ControlRemoteSessionReply, ControlRemoteSessionRpc,
        ControlSessionReply, ControlSessionScope, DeliverRemotePromptOutcomeReply,
        ExecutePromptSessionReply, ListWorkspaceSessions, ListWorkspaceSessionsReply,
        ListWorkspaceSessionsRpc, MachineSessionControlState, PromptRemoteSession,
        PromptRemoteSessionRpc, ReadMachineSessionControlState, ReadMachineSessionControlStateRpc,
        RemotePromptDelivery, RemotePromptOutcome, RemotePromptPayload, RemoteSessionAction,
        RemoteSessionStanding, ReportRemotePromptOutcome, ReportRemotePromptOutcomeReply,
        ReportRemotePromptOutcomeRpc, SavedSessionState,
    },
};

async fn forward<R: CentralLinkRpc<Target = OrganizationId>>(
    socket: &mut WebSocket,
    org: &OrganizationId,
    body: R::Request,
) -> Result<(CorrelationId, MacCall)> {
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: forward_id()?,
            request: Box::new(R::request(Envelope {
                target: org.clone(),
                body,
            })),
        }),
    )
    .await?;
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = receive_frame(socket).await?
    else {
        return Err("expected a call on the same Mac socket".into());
    };
    Ok((correlation_id, *request))
}

fn forward_id() -> Result<CorrelationId> {
    Ok("019f0000-0000-7000-8000-00000000ef11".parse()?)
}

async fn respond<R: CentralLinkRpc<Target = OrganizationId>>(
    socket: &mut WebSocket,
    org: &OrganizationId,
    correlation_id: CorrelationId,
    reply: MacCallReply,
) -> Result<R::Reply> {
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id,
            result: Box::new(TypedCallResult::Answered { reply }),
        }),
    )
    .await?;
    answer::<R>(read_reply(socket, &forward_id()?).await?, org)
}

pub async fn remote_session_operations_on_one_link(
    socket: &mut WebSocket,
    org: &OrganizationId,
    machine: MachineId,
    interrupt: impl AsyncFnOnce(&mut WebSocket) -> Result<Option<String>>,
) -> Result<()> {
    announce_mac_calls(
        socket,
        vec![
            MacCallKind::CreateSession,
            MacCallKind::ControlSession,
            MacCallKind::PromptSession,
            MacCallKind::DeliverRemotePromptOutcome,
            MacCallKind::StagePromptPart,
            MacCallKind::ReadPromptPart,
        ],
    )
    .await?;
    let (caller, secret) = register_session(socket, org, "remote-origin").await?;
    let mut create = parent_delegate_request(
        "019f0000-0000-7000-8000-00000000ef12",
        machine.clone(),
        SESSION_WORKSPACE.parse()?,
        &caller,
        &secret,
        "auto",
    );
    create.delegate = false;
    create.agent_program = HarnessKind::Codex;
    create.model = Some("fixture".into());
    create.effort = Some("medium".into());
    let (corr, MacCall::CreateSession(frame)) =
        forward::<CreateSessionRpc>(socket, org, create).await?
    else {
        return Err("ordinary Codex start did not reach target".into());
    };
    assert_eq!(
        frame.body.creator,
        RemoteCreateCreator::OrdinarySessionCreator {
            creator_central_session_id: caller.clone()
        }
    );
    let execution = fleet_identity_protocol::SessionStartExecution::new(
        frame.body.operation_id,
        frame.body.mode,
        frame.body.access,
    )?;
    let mut record = RegisterFleetSession {
        agent_session_id: "remote-managed".parse()?,
        workspace_id: Some(SESSION_WORKSPACE.parse()?),
        agent_program: HarnessKind::Codex,
        session_kind: SessionKind::Delegate {
            parent: caller.clone(),
        },
        creator: SessionCreator::CentralGrant {
            grant: frame.body.grant,
            execution,
        },
        mode: RegisterMode::Initial {},
        title: None,
        working_folder: None,
        summary: None,
    };
    let wrong = call::<RegisterFleetSessionRpc>(socket, org, record.clone()).await?;
    assert_eq!(
        answer::<RegisterFleetSessionRpc>(wrong, org)?,
        RegisterFleetSessionReply::Refused {
            reason: fleet_identity_protocol::RegisterSessionRefusal::CreatorNotAllowed {}
        }
    );
    record.session_kind = SessionKind::Ordinary {};
    let registered = call::<RegisterFleetSessionRpc>(socket, org, record).await?;
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        ..
    } = answer::<RegisterFleetSessionRpc>(registered, org)?
    else {
        return Err("grant was lost after a wrong-kind attempt".into());
    };
    let endpoint = RemoteProviderEndpoint {
        service_id: DISTINCT_SERVICE_ID.to_owned(),
        endpoint_id: "codex-local".to_owned(),
    };
    let created = respond::<CreateSessionRpc>(
        socket,
        org,
        corr,
        MacCallReply::CreateSession(Envelope {
            target: frame.target,
            body: ExecuteCreateSessionReply::Created {
                session: address.clone(),
                central_session_id: central_session_id.clone(),
                provider_endpoint: endpoint.clone(),
            },
        }),
    )
    .await?;
    assert_eq!(
        created,
        CreateRemoteSessionReply::Created {
            target: address.clone(),
            central_session_id: central_session_id.clone(),
            provider_endpoint: endpoint
        }
    );
    let proof = SessionRequestProof {
        central_session_id: caller.clone(),
        secret,
    };
    let prompt = PromptRemoteSession {
        caller_session: proof.clone(),
        target_machine_id: machine.clone(),
        target_session_id: address.session_id.clone(),
        operation_id: "019f0000-0000-7000-8000-00000000ef13".parse()?,
        payload: RemotePromptPayload::Inline {
            text: "\n".repeat(128 * 1024).try_into()?,
        },
        delivery: RemotePromptDelivery::Auto,
        effort: Some("medium".into()),
    };
    let (corr, MacCall::PromptSession(frame)) =
        forward::<PromptRemoteSessionRpc>(socket, org, prompt.clone()).await?
    else {
        return Err("prompt was not forwarded".into());
    };
    assert_eq!(frame.body.payload, prompt.payload);
    assert_eq!(frame.body.target_standing, RemoteSessionStanding::Active);
    assert_eq!(frame.body.caller_central_session_id, caller);
    // No prompt acknowledgement yet. This second call must finish on the same connection.
    let listed = call::<ListWorkspaceSessionsRpc>(
        socket,
        org,
        ListWorkspaceSessions {
            caller_session: proof.clone(),
            workspace_id: None,
            machine_id: Some(machine.clone()),
            mode: Default::default(),
            limit: Default::default(),
            cursor: None,
        },
    )
    .await?;
    let ListWorkspaceSessionsReply::Listed {
        sessions,
        skipped_rows: 0,
        ..
    } = answer::<ListWorkspaceSessionsRpc>(listed, org)?
    else {
        return Err("list blocked during prompt".into());
    };
    assert!(sessions.iter().any(|s| s.session_id == address.session_id
        && s.machine_id == machine
        && s.session_kind == SessionKind::Ordinary {}));
    let acceptance = ExecutePromptSessionReply::Accepted {
        operation_id: prompt.operation_id.clone(),
    };
    assert_eq!(
        respond::<PromptRemoteSessionRpc>(
            socket,
            org,
            corr,
            MacCallReply::PromptSession(Envelope {
                target: frame.target,
                body: acceptance.clone()
            })
        )
        .await?,
        acceptance
    );

    let (corr, MacCall::ControlSession(frame)) = forward::<ControlRemoteSessionRpc>(
        socket,
        org,
        ControlRemoteSession {
            caller_session: proof.clone(),
            target_machine_id: machine.clone(),
            target_session_id: address.session_id.clone(),
            action: RemoteSessionAction::Close,
        },
    )
    .await?
    else {
        return Err("no close signal".into());
    };
    assert_eq!(
        frame.body.scope,
        ControlSessionScope::Single {
            target_session_id: address.session_id.clone(),
            central_session_id: central_session_id.clone()
        }
    );
    let confirmed = call::<ReadMachineSessionControlStateRpc>(
        socket,
        org,
        ReadMachineSessionControlState::new(vec![central_session_id])?,
    )
    .await?;
    let confirmed = answer::<ReadMachineSessionControlStateRpc>(confirmed, org)?;
    assert!(
        matches!(confirmed.states.as_slice(),[row] if matches!(row.state,MachineSessionControlState::Closed{..}))
    );
    let closed = respond::<ControlRemoteSessionRpc>(
        socket,
        org,
        corr,
        MacCallReply::ControlSession(Envelope {
            target: frame.target,
            body: ControlSessionReply::Synced {},
        }),
    )
    .await?;
    assert!(matches!(
        closed,
        ControlRemoteSessionReply::Saved {
            state: SavedSessionState::Closed { .. },
            target_notified: true
        }
    ));
    let outcome = RemotePromptOutcome::Steered {
        turn_approver: Some("fixture".into()),
    };
    let (corr, MacCall::DeliverRemotePromptOutcome(push)) =
        forward::<ReportRemotePromptOutcomeRpc>(
            socket,
            org,
            ReportRemotePromptOutcome {
                operation_id: prompt.operation_id,
                target_session_id: address.session_id.clone(),
                caller_central_session_id: caller,
                outcome: outcome.clone(),
            },
        )
        .await?
    else {
        return Err("closed session lost its answer".into());
    };
    assert_eq!(push.body.target, address);
    assert_eq!(push.body.outcome, outcome);
    let delivered = respond::<ReportRemotePromptOutcomeRpc>(
        socket,
        org,
        corr,
        MacCallReply::DeliverRemotePromptOutcome(Envelope {
            target: push.target,
            body: DeliverRemotePromptOutcomeReply::Delivered {},
        }),
    )
    .await?;
    assert_eq!(delivered, ReportRemotePromptOutcomeReply::Delivered {});
    if let Some(token) = interrupt(socket).await? {
        let reopen = ControlRemoteSession {
            caller_session: proof,
            target_machine_id: machine,
            target_session_id: address.session_id,
            action: RemoteSessionAction::Reopen,
        };
        let (corr, MacCall::ControlSession(signal)) =
            forward::<ControlRemoteSessionRpc>(socket, org, reopen).await?
        else {
            return Err("no reopen signal".into());
        };
        assert!(matches!(
            signal.body.scope,
            ControlSessionScope::Single { .. }
        ));
        let failure = MacCallReply::ControlSession(Envelope {
            target: signal.target,
            body: ControlSessionReply::Failed {},
        });

        mac_reply(socket, corr, failure.clone()).await?;
        for _ in 0..2 {
            let (next, call) = next_control(socket).await?;
            assert!(matches!(call, ControlSessionScope::Single { .. }));
            mac_reply(socket, next, failure.clone()).await?;
        }
        let saved =
            answer::<ControlRemoteSessionRpc>(read_reply(socket, &forward_id()?).await?, org)?;
        assert!(matches!(
            saved,
            ControlRemoteSessionReply::Saved {
                state: SavedSessionState::Open {},
                target_notified: false
            }
        ));
        let correlation_id: CorrelationId = "019f0000-0000-7000-8000-00000000ef31".parse()?;
        send_frame(
            socket,
            LinkFrame::Data(DataFrame::RenewMachineToken {
                correlation_id: correlation_id.clone(),
                token: token.try_into()?,
            }),
        )
        .await?;
        let LinkFrame::Data(DataFrame::MachineTokenRenewal {
            correlation_id: returned,
            result: central_link_protocol::TokenRenewalResult::Renewed { .. },
        }) = receive_frame(socket).await?
        else {
            return Err("expected successful renewal before the catch-up".into());
        };
        assert_eq!(returned, correlation_id);
    }
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = receive_frame(socket).await?
    else {
        return Err("missing wake recovery".into());
    };
    let MacCall::ControlSession(full) = *request else {
        return Err("wrong wake recovery call".into());
    };
    assert_eq!(full.body.scope, ControlSessionScope::FullSync {});
    mac_reply(
        socket,
        correlation_id,
        MacCallReply::ControlSession(Envelope {
            target: full.target,
            body: ControlSessionReply::Synced {},
        }),
    )
    .await?;
    Ok(())
}

async fn mac_reply(
    socket: &mut WebSocket,
    correlation_id: CorrelationId,
    reply: MacCallReply,
) -> Result<()> {
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id,
            result: Box::new(TypedCallResult::Answered { reply }),
        }),
    )
    .await
}

async fn next_control(socket: &mut WebSocket) -> Result<(CorrelationId, ControlSessionScope)> {
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = receive_frame(socket).await?
    else {
        return Err("missing retry".into());
    };
    let MacCall::ControlSession(control) = *request else {
        return Err("wrong retry".into());
    };
    Ok((correlation_id, control.body.scope))
}

/// Kill the requesting link after the target receives its Single. This releases
/// the active Worker RPC while retaining the target socket and its persisted debt.
pub async fn interrupt_control_on_another_link(
    fixture: &impl crate::parent_approval_scenarios::CompetingApprovalFixture,
    socket: &mut WebSocket,
) -> Result<()> {
    let target = fixture.target()?;
    let org = &target.organization_id;
    let (_, mut source) = fixture.connect_competing_machine().await?;
    let (caller, secret) = register_session(&mut source, org, "remote-interrupt-origin").await?;
    let request = parent_delegate_request(
        "019f0000-0000-7000-8000-00000000ef37",
        target.machine_id.clone(),
        SESSION_WORKSPACE.parse()?,
        &caller,
        &secret,
        "acceptEdits",
    );
    let request_id = super::send_create_session(
        &mut source,
        "019f0000-0000-7000-8000-00000000ef38",
        org,
        request,
    )
    .await?;
    let (corr, create) = super::recv_execute_create(socket).await?;
    let execution = fleet_identity_protocol::SessionStartExecution::new(
        create.body.operation_id,
        create.body.mode,
        create.body.access,
    )?;
    let registered = call::<RegisterFleetSessionRpc>(
        socket,
        org,
        RegisterFleetSession {
            agent_session_id: "remote-interrupt-child".parse()?,
            workspace_id: Some(create.body.workspace_id),
            agent_program: HarnessKind::Claude,
            session_kind: SessionKind::Delegate {
                parent: caller.clone(),
            },
            creator: SessionCreator::CentralGrant {
                grant: create.body.grant,
                execution,
            },
            mode: RegisterMode::Initial {},
            title: None,
            working_folder: None,
            summary: None,
        },
    )
    .await?;
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        ..
    } = answer::<RegisterFleetSessionRpc>(registered, org)?
    else {
        return Err("missing target registration".into());
    };
    mac_reply(
        socket,
        corr,
        MacCallReply::CreateSession(Envelope {
            target: create.target,
            body: ExecuteCreateSessionReply::Created {
                session: address.clone(),
                central_session_id: central_session_id.clone(),
                provider_endpoint: RemoteProviderEndpoint {
                    service_id: DISTINCT_SERVICE_ID.into(),
                    endpoint_id: "claude-local".into(),
                },
            },
        }),
    )
    .await?;
    assert!(
        matches!(super::recv_create_reply(&mut source,&request_id,org).await?,CreateRemoteSessionReply::Created{target,..} if target==address)
    );
    send_frame(
        &mut source,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: forward_id()?,
            request: Box::new(ControlRemoteSessionRpc::request(Envelope {
                target: org.clone(),
                body: ControlRemoteSession {
                    caller_session: SessionRequestProof {
                        central_session_id: caller,
                        secret,
                    },
                    target_machine_id: address.machine_id,
                    target_session_id: address.session_id.clone(),
                    action: RemoteSessionAction::Close,
                },
            })),
        }),
    )
    .await?;
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = receive_frame(socket).await?
    else {
        return Err("missing control signal".into());
    };
    let MacCall::ControlSession(signal) = *request else {
        return Err("unexpected call".into());
    };
    assert_eq!(
        signal.body.scope,
        ControlSessionScope::Single {
            target_session_id: address.session_id,
            central_session_id
        }
    );
    source
        .close(reqwest_websocket::CloseCode::Normal, None)
        .await?;
    fixture.reopen_after_clock_rollback().await?;
    mac_reply(
        socket,
        correlation_id,
        MacCallReply::ControlSession(Envelope {
            target: signal.target,
            body: ControlSessionReply::Failed {},
        }),
    )
    .await
}
