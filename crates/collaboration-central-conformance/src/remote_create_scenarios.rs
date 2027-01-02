#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Dual-host Central `CreateSession` (`CallMac(CreateSession)`) conformance scenarios.
//!
//! Both Tokio and Cloudflare Workerd run these exact journeys over the real
//! authenticated machine WebSocket to verify:
//! - `MacCallKind::CreateSession` capability enforcement,
//! - `CentralCall::CreateSession` -> `CallMac(CreateSession)` grant minting,
//! - single-use `SessionCreator::CentralGrant` consumption + replay refusal (`WrongSecret`),
//! - authoritative `providerEndpoint` passthrough & `actor_delegates` SQLite commitment,
//! - H3 refusal when a target replies `Created` without consuming its grant,
//! - fail-closed `FullAccessForbidden` refusal (`bypassPermissions`).

use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{ApprovalLinkFixture, announce_mac_calls, receive_frame, send_frame},
    session_link_scenarios::{SESSION_WORKSPACE, answer, call, register_session},
};
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, LinkFrame, MacCall, MacCallKind, MacLinkRpc,
    SessionRequestProof, TypedCallResult,
    session_create_rpc::{
        CreateRemoteSessionRefusal, CreateRemoteSessionReply, CreateRemoteSessionRequest,
        CreateSessionRpc, ExecuteCreateSession, ExecuteCreateSessionReply, ExecuteCreateSessionRpc,
        RemoteProviderEndpoint, RemoteSessionAccess,
    },
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::{
    HarnessKind, OrganizationId, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode,
    SessionCreator, SessionKind, SessionSecret,
};
use fleet_rpc::Envelope;
use reqwest_websocket::WebSocket;
use workspace_ids::{CentralSessionId, MachineId, SessionId, SessionRef, WorkspaceId};

const DISTINCT_SERVICE_ID: &str = "019c0000-0000-7000-8000-00000000b999";

async fn send_create_session(
    socket: &mut WebSocket,
    correlation_id: &str,
    organization: &OrganizationId,
    request: CreateRemoteSessionRequest,
) -> Result<CorrelationId> {
    let correlation: CorrelationId = correlation_id.parse()?;
    let call_frame = CreateSessionRpc::request(Envelope {
        target: organization.clone(),
        body: request,
    });
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation.clone(),
            request: Box::new(call_frame),
        }),
    )
    .await?;
    Ok(correlation)
}

async fn recv_execute_create(
    socket: &mut WebSocket,
) -> Result<(
    CorrelationId,
    Envelope<central_link_protocol::session_create_rpc::CreateSessionTarget, ExecuteCreateSession>,
)> {
    let frame = receive_frame(socket).await?;
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = frame
    else {
        return Err(format!("expected DataFrame::CallMac, got {frame:?}").into());
    };
    let MacCall::CreateSession(envelope) = *request else {
        return Err(format!("expected CallMac::CreateSession, got {request:?}").into());
    };
    Ok((correlation_id, envelope))
}

async fn recv_create_reply(
    socket: &mut WebSocket,
    expected_correlation: &CorrelationId,
    organization: &OrganizationId,
) -> Result<CreateRemoteSessionReply> {
    let frame = receive_frame(socket).await?;
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = frame
    else {
        return Err(format!("expected CentralCallReply, got {frame:?}").into());
    };
    if &correlation_id != expected_correlation {
        return Err(format!(
            "unexpected correlation {correlation_id:?}, expected {expected_correlation:?}"
        )
        .into());
    }
    answer::<CreateSessionRpc>(*result, organization)
}

fn parent_delegate_request(
    operation_id: &str,
    target_machine_id: MachineId,
    workspace_id: WorkspaceId,
    parent_id: &CentralSessionId,
    parent_secret: &SessionSecret,
    mode: &str,
) -> CreateRemoteSessionRequest {
    CreateRemoteSessionRequest {
        operation_id: operation_id.to_owned(),
        target_machine_id,
        workspace_id: Some(workspace_id),
        agent_program: HarnessKind::Claude,
        working_directory: "/tmp/conformance-remote-create".to_owned(),
        access: RemoteSessionAccess::WorkspaceWrite,
        mode: mode.to_owned(),
        model: None,
        effort: None,
        fast: None,
        work_roots: Vec::new(),
        caller_session: Some(SessionRequestProof {
            central_session_id: parent_id.clone(),
            secret: parent_secret.clone(),
        }),
        delegate: true,
    }
}

/// Proves the complete `CreateSession` round-trip (`CallCentral` -> `CallMac` ->
/// `RegisterFleetSession(CentralGrant)` -> replay refusal -> `MacCallReply` -> `CentralCallReply`),
/// plus `actor_delegates` persistence and authoritative `providerEndpoint` passthrough.
pub async fn remote_create_grant_roundtrip_replay_and_endpoint_parity(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let org = &target.organization_id;
    let workspace_id: WorkspaceId = SESSION_WORKSPACE.parse()?;
    let mut socket = fixture.connect_without_capabilities().await?;
    let (mut parent_id, mut parent_secret) =
        register_session(&mut socket, org, "remote-parent").await?;

    // Before advertising MacCallKind::CreateSession, Central refuses as MachineDoesNotHandleCreate.
    let no_cap_reply = call::<CreateSessionRpc>(
        &mut socket,
        org,
        parent_delegate_request(
            "019f0000-0000-7000-8000-00000000e100",
            target.machine_id.clone(),
            workspace_id.clone(),
            &parent_id,
            &parent_secret,
            "acceptEdits",
        ),
    )
    .await?;
    assert_eq!(
        answer::<CreateSessionRpc>(no_cap_reply, org)?,
        CreateRemoteSessionReply::Refused {
            reason: CreateRemoteSessionRefusal::MachineDoesNotHandleCreate {},
        }
    );

    // Advertise MacCallKind::CreateSession capability on this machine socket.
    announce_mac_calls(&mut socket, vec![MacCallKind::CreateSession]).await?;

    // Step 1: Full-access mode is refused fail-closed before dispatching CallMac.
    let full_access_reply = call::<CreateSessionRpc>(
        &mut socket,
        org,
        parent_delegate_request(
            "019f0000-0000-7000-8000-00000000e101",
            target.machine_id.clone(),
            workspace_id.clone(),
            &parent_id,
            &parent_secret,
            "bypassPermissions",
        ),
    )
    .await?;
    assert_eq!(
        answer::<CreateSessionRpc>(full_access_reply, org)?,
        CreateRemoteSessionReply::Refused {
            reason: CreateRemoteSessionRefusal::FullAccessForbidden {},
        }
    );

    for (correlation, operation, agent) in [
        (
            "019f0000-0000-7000-8000-00000000e102",
            "019f0000-0000-7000-8000-00000000e103",
            "remote-delegate-conformance-1",
        ),
        (
            "019f0000-0000-7000-8000-00000000e106",
            "019f0000-0000-7000-8000-00000000e107",
            "remote-delegate-conformance-2",
        ),
    ] {
        // Step 2: Authorized Parent->Delegate remote create dispatches CallMac(CreateSession).
        let create_corr = send_create_session(
            &mut socket,
            correlation,
            org,
            parent_delegate_request(
                operation,
                target.machine_id.clone(),
                workspace_id.clone(),
                &parent_id,
                &parent_secret,
                "acceptEdits",
            ),
        )
        .await?;

        let (mac_corr, exec_env) = recv_execute_create(&mut socket).await?;
        assert_eq!(exec_env.body.operation_id, operation);
        assert_eq!(exec_env.body.workspace_id, workspace_id);

        // The original call is still waiting. Check the binding and try invalid
        // presentations on this same socket before spending the one valid grant.
        use central_link_protocol::session_lifecycle_rpc::CheckSessionStartEligibilityRpc;
        use fleet_identity_protocol::{
            CheckSessionStartEligibility, RegisterSessionRefusal as Denial,
            SessionStartEligibility, StartAuthority,
        };
        let execution = fleet_identity_protocol::SessionStartExecution::new(
            exec_env.body.operation_id.clone(),
            exec_env.body.mode.clone(),
            exec_env.body.access,
        )?;
        let proposal = CheckSessionStartEligibility {
            execution: execution.clone(),
            workspace_id: workspace_id.clone(),
            agent_program: HarnessKind::Claude,
            authority: StartAuthority::ParentGrant {
                grant: exec_env.body.grant.clone(),
                parent: parent_id.clone(),
            },
        };
        let other: WorkspaceId = "019f0000-0000-7000-8000-00000000eeee".parse()?;
        let mut wrong = proposal.clone();
        wrong.workspace_id = other.clone();
        let preflight = call::<CheckSessionStartEligibilityRpc>(&mut socket, org, wrong).await?;
        assert_eq!(
            answer::<CheckSessionStartEligibilityRpc>(preflight, org)?,
            SessionStartEligibility::Refused {
                reason: Denial::CrossWorkspaceDelegateDenied {}
            }
        );
        for (kind, workspace, reason) in [
            (
                SessionKind::Ordinary {},
                workspace_id.clone(),
                Denial::CreatorNotAllowed {},
            ),
            (
                SessionKind::Ordinary {},
                other.clone(),
                Denial::CreatorNotAllowed {},
            ),
            (
                SessionKind::Delegate {
                    parent: parent_id.clone(),
                },
                other,
                Denial::CrossWorkspaceDelegateDenied {},
            ),
        ] {
            let bad = RegisterFleetSession {
                agent_session_id: "forbidden-delegate".parse()?,
                workspace_id: Some(workspace),
                agent_program: HarnessKind::Claude,
                session_kind: kind,
                creator: SessionCreator::CentralGrant {
                    execution: execution.clone(),
                    grant: exec_env.body.grant.clone(),
                },
                mode: RegisterMode::Initial {},
                title: None,
                working_folder: None,
                summary: None,
            };
            let reply = call::<RegisterFleetSessionRpc>(&mut socket, org, bad).await?;
            assert_eq!(
                answer::<RegisterFleetSessionRpc>(reply, org)?,
                RegisterFleetSessionReply::Refused { reason }
            );
        }
        let answer_check =
            call::<CheckSessionStartEligibilityRpc>(&mut socket, org, proposal.clone()).await?;
        assert_eq!(
            answer::<CheckSessionStartEligibilityRpc>(answer_check, org)?,
            SessionStartEligibility::Eligible {
                workspace_id: workspace_id.clone(),
                binding: proposal.binding()?
            }
        );

        // Target Mac consumes the single-use CentralGrant via RegisterFleetSession.
        let child_agent_id: SessionId = agent.parse()?;
        let reg_result = call::<RegisterFleetSessionRpc>(
            &mut socket,
            org,
            RegisterFleetSession {
                agent_session_id: child_agent_id.clone(),
                workspace_id: Some(workspace_id.clone()),
                agent_program: HarnessKind::Claude,
                session_kind: SessionKind::Delegate {
                    parent: parent_id.clone(),
                },
                creator: SessionCreator::CentralGrant {
                    execution: execution.clone(),
                    grant: exec_env.body.grant.clone(),
                },
                mode: RegisterMode::Initial {},
                title: None,
                working_folder: None,
                summary: None,
            },
        )
        .await?;
        let RegisterFleetSessionReply::Registered {
            central_session_id: child_central_id,
            secret: child_secret,
            ..
        } = answer::<RegisterFleetSessionRpc>(reg_result, org)?
        else {
            return Err("CentralGrant RegisterFleetSession did not succeed".into());
        };

        // Single-use grant replay MUST be refused with WrongSecret.
        let replay_result = call::<RegisterFleetSessionRpc>(
            &mut socket,
            org,
            RegisterFleetSession {
                agent_session_id: "remote-delegate-replay".parse()?,
                workspace_id: Some(workspace_id.clone()),
                agent_program: HarnessKind::Claude,
                session_kind: SessionKind::Delegate {
                    parent: parent_id.clone(),
                },
                creator: SessionCreator::CentralGrant {
                    execution: execution.clone(),
                    grant: exec_env.body.grant.clone(),
                },
                mode: RegisterMode::Initial {},
                title: None,
                working_folder: None,
                summary: None,
            },
        )
        .await?;
        assert!(matches!(
            answer::<RegisterFleetSessionRpc>(replay_result, org)?,
            RegisterFleetSessionReply::WrongSecret {}
        ));

        // Target Mac replies Created with its distinct authoritative provider_endpoint.
        let child_session_ref = SessionRef {
            machine_id: target.machine_id.clone(),
            session_id: child_agent_id,
        };
        let provider_endpoint = RemoteProviderEndpoint {
            service_id: DISTINCT_SERVICE_ID.to_owned(),
            endpoint_id: "claude-local".to_owned(),
        };
        send_frame(
            &mut socket,
            LinkFrame::Data(DataFrame::MacCallReply {
                correlation_id: mac_corr,
                result: Box::new(TypedCallResult::Answered {
                    reply: ExecuteCreateSessionRpc::reply(Envelope {
                        target: exec_env.target,
                        body: ExecuteCreateSessionReply::Created {
                            session: child_session_ref.clone(),
                            central_session_id: child_central_id.clone(),
                            provider_endpoint: provider_endpoint.clone(),
                        },
                    }),
                }),
            }),
        )
        .await?;

        // Caller receives Created with exact committed central_session_id & authoritative providerEndpoint.
        let created = recv_create_reply(&mut socket, &create_corr, org).await?;
        assert_eq!(
            created,
            CreateRemoteSessionReply::Created {
                target: child_session_ref,
                central_session_id: child_central_id.clone(),
                provider_endpoint,
            }
        );

        // Verify Central's owning SQLite store persisted the actor_delegates edge.
        let rows = fixture
        .read(Statement {
            sql: "SELECT delegate_session_id, parent_session_id FROM actor_delegates WHERE delegate_session_id = ?",
            args: vec![SqlValue::Text(child_central_id.to_string())],
        })
        .await?
        .rows;
        assert_eq!(
            rows,
            vec![vec![
                SqlValue::Text(child_central_id.to_string()),
                SqlValue::Text(parent_id.to_string()),
            ]]
        );

        parent_id = child_central_id;
        parent_secret = child_secret;
    }
    let refused = call::<CreateSessionRpc>(
        &mut socket,
        org,
        parent_delegate_request(
            "019f0000-0000-7000-8000-00000000e108",
            target.machine_id.clone(),
            workspace_id.clone(),
            &parent_id,
            &parent_secret,
            "acceptEdits",
        ),
    )
    .await?;
    assert_eq!(
        answer::<CreateSessionRpc>(refused, org)?,
        CreateRemoteSessionReply::Refused {
            reason: CreateRemoteSessionRefusal::CreatorNotAllowed {},
        }
    );
    let child_central_id = parent_id;
    let (parent_id, parent_secret) = register_session(&mut socket, org, "spoof-parent").await?;

    // Step 3 (H3): Replying Created WITHOUT consuming the grant MUST be refused by Central.
    let spoof_corr = send_create_session(
        &mut socket,
        "019f0000-0000-7000-8000-00000000e104",
        org,
        parent_delegate_request(
            "019f0000-0000-7000-8000-00000000e105",
            target.machine_id.clone(),
            workspace_id,
            &parent_id,
            &parent_secret,
            "acceptEdits",
        ),
    )
    .await?;
    let (spoof_mac_corr, spoof_env) = recv_execute_create(&mut socket).await?;
    send_frame(
        &mut socket,
        LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id: spoof_mac_corr,
            result: Box::new(TypedCallResult::Answered {
                reply: ExecuteCreateSessionRpc::reply(Envelope {
                    target: spoof_env.target,
                    body: ExecuteCreateSessionReply::Created {
                        session: SessionRef {
                            machine_id: target.machine_id,
                            session_id: "spoofed-session".parse()?,
                        },
                        central_session_id: child_central_id,
                        provider_endpoint: RemoteProviderEndpoint {
                            service_id: DISTINCT_SERVICE_ID.to_owned(),
                            endpoint_id: "claude-local".to_owned(),
                        },
                    },
                }),
            }),
        }),
    )
    .await?;
    let spoof_reply = recv_create_reply(&mut socket, &spoof_corr, org).await?;
    assert!(
        matches!(
            spoof_reply,
            CreateRemoteSessionReply::Refused {
                reason: CreateRemoteSessionRefusal::ExecutionFailed { .. }
            }
        ),
        "unconsumed grant must never return Created: {spoof_reply:?}"
    );

    Ok(())
}

#[path = "remote_session_scenarios.rs"]
mod remote_session_scenarios;
pub use remote_session_scenarios::{
    interrupt_control_on_another_link, remote_session_operations_on_one_link,
};
