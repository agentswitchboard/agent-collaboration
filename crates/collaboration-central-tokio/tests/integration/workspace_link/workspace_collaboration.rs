//! Dual-host V1 parity (Tokio WebSocket links):
//! 1) Machine link `/link` refuses `CentralCall::WorkspaceCollaboration` with `LinkCallRefusal::NotPermitted`
//!    and keeps the link healthy for subsequent calls.
//! 2) Person link `/ws/cli` enforces `organization:view` on reads and `workspace:create` + fresh second-factor
//!    on writes, returning full bilateral lifecycle answers when authorized.
use super::{receive, send, signed, start_fixture};
use central_link_protocol::{
    CentralCall, CentralCallReply, CorrelationId, DataFrame, FrameDirection, LinkCallRefusal,
    LinkFrame, TypedCallResult, decode_text, encode_text,
    person_link_rpc::{
        CollaborationPageLimit, CreateOrganizationWorkspace, CreateOrganizationWorkspaceResult,
        WorkspaceCollaborationAnswer, WorkspaceCollaborationOperation,
        WorkspaceCollaborationResult, WorkspaceCollaborationState, WorkspaceCreateDescription,
        WorkspaceCreateName,
    },
};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    fixture_link_reader::read_fixture_frame,
    signin_fixtures::person_link::{LinkRoute, client_link_bearer},
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use futures_util::SinkExt;
use reqwest_websocket::{Message, RequestBuilderExt, WebSocket};
use serde_json::json;
use workspace_ids::{RequestId, WorkspaceId};

const WS_FAKE_A: &str = "019f0000-0000-7000-8000-00000000d101";
const WS_FAKE_B: &str = "019f0000-0000-7000-8000-00000000d102";

async fn seed_person_floors<H, S>(
    runtime: &collaboration_central_core::WorkspaceRuntime<H, S>,
) -> Result<()>
where
    H: fleet_runtime_ports::CentralStore,
    S: fleet_runtime_ports::WorkspaceStores,
{
    for floor in [
        json!({
            "kind": "organization",
            "organizationId": signed::ORGANIZATION,
            "revision": 3,
            "state": "active",
            "permissionPolicyDigest": signed::POLICY
        }),
        json!({
            "kind": "person",
            "organizationId": signed::ORGANIZATION,
            "personId": signed::OWNER,
            "subjectId": signed::OWNER_SUBJECT,
            "revision": 4,
            "state": "active"
        }),
    ] {
        runtime
            .deliver_authorization_revision(&serde_json::from_value(floor)?)
            .await?;
    }
    Ok(())
}

async fn send_person_call(
    socket: &mut WebSocket,
    correlation_id: &str,
    request: CentralCall,
) -> Result<TypedCallResult<CentralCallReply>> {
    let correlation: CorrelationId = correlation_id.parse()?;
    let frame = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation.clone(),
        request: Box::new(request),
    });
    let text = encode_text(&frame, FrameDirection::ToCentral)?;
    socket.send(Message::Text(text)).await?;
    let Some(message) = read_fixture_frame(socket, "person collaboration reply").await? else {
        return Err("person socket closed before reply".into());
    };
    let Message::Text(reply_text) = message? else {
        return Err("expected text reply on person socket".into());
    };
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id: observed,
        result,
    }) = decode_text(&reply_text, FrameDirection::ToRouter)?
    else {
        return Err("expected CentralCallReply".into());
    };
    if observed != correlation {
        return Err(format!("correlation mismatch: {observed:?} != {correlation:?}").into());
    }
    Ok(*result)
}

#[tokio::test]
async fn machine_link_refuses_workspace_collaboration_as_not_permitted_and_person_link_enforces_auth()
-> Result<()> {
    let fixture = start_fixture().await?;
    let observed = async {
        // Part 1: Machine link `/link` MUST refuse CentralCall::WorkspaceCollaboration with NotPermitted.
        let mut machine_socket = fixture.connect().await?;
        let _welcome = receive(&mut machine_socket).await?;
        let org: OrganizationId = signed::ORGANIZATION.to_owned().try_into()?;
        let corr: CorrelationId = "019f0000-0000-7000-8000-00000000d201".parse()?;
        send(
            &mut machine_socket,
            &LinkFrame::Data(DataFrame::CallCentral {
                correlation_id: corr.clone(),
                request: Box::new(CentralCall::WorkspaceCollaboration(Envelope {
                    target: org.clone(),
                    body: WorkspaceCollaborationOperation::Propose {
                        request_id: "019f0000-0000-7000-8000-00000000d202".parse()?,
                        proposing_workspace_id: WS_FAKE_A.parse()?,
                        peer_workspace_id: WS_FAKE_B.parse()?,
                    },
                })),
            }),
        )
        .await?;
        let reply = receive(&mut machine_socket).await?;
        let expected_refusal = LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id: corr,
            result: Box::new(TypedCallResult::Refused {
                reason: LinkCallRefusal::NotPermitted,
            }),
        });
        if reply != expected_refusal {
            return Err(format!("expected NotPermitted on machine link, got {reply:?}").into());
        }
        // Machine socket remains open and healthy afterwards.
        send(&mut machine_socket, &LinkFrame::Ping).await?;
        let pong = receive(&mut machine_socket).await?;
        if pong != LinkFrame::Pong {
            return Err(format!("expected Pong, got {pong:?}").into());
        }
        drop(machine_socket);

        // Part 2: Person link `/ws/cli` authorization & roundtrip.
        let runtime = fixture.host.central(&fixture.organization_id).await?;
        seed_person_floors(&runtime).await?;
        let cli_url = format!(
            "{}/ws/cli",
            fixture
                .url(fixture.organization_id.as_str())
                .strip_suffix("/link")
                .ok_or("machine link url")?
        );
        let client = fixture.client()?;

        // 2a) Person WITHOUT fresh second-factor: write is refused with NotPermitted, read succeeds.
        let mut no_2fa_person = signed::Person::owner(signed::ORGANIZATION, signed::NOW_SECONDS)?;
        no_2fa_person.second_factor_at = None;
        let no_2fa_bearer = client_link_bearer(
            &no_2fa_person,
            LinkRoute::Cli,
            signed::NOW_SECONDS,
            300,
            600,
        )?;
        let mut no_2fa_socket = client
            .get(&cli_url)
            .upgrade()
            .protocols([
                "switchboard.v1".to_owned(),
                format!("bearer.{no_2fa_bearer}"),
            ])
            .send()
            .await?
            .into_websocket()
            .await?;
        let write_refused = send_person_call(
            &mut no_2fa_socket,
            "019f0000-0000-7000-8000-00000000d203",
            CentralCall::WorkspaceCollaboration(Envelope {
                target: org.clone(),
                body: WorkspaceCollaborationOperation::Propose {
                    request_id: "019f0000-0000-7000-8000-00000000d204".parse()?,
                    proposing_workspace_id: WS_FAKE_A.parse()?,
                    peer_workspace_id: WS_FAKE_B.parse()?,
                },
            }),
        )
        .await?;
        if write_refused
            != (TypedCallResult::Refused {
                reason: LinkCallRefusal::NotPermitted,
            })
        {
            return Err(format!("expected NotPermitted without 2FA, got {write_refused:?}").into());
        }
        let read_ok = send_person_call(
            &mut no_2fa_socket,
            "019f0000-0000-7000-8000-00000000d205",
            CentralCall::WorkspaceCollaboration(Envelope {
                target: org.clone(),
                body: WorkspaceCollaborationOperation::List {
                    workspace_id: WS_FAKE_A.parse()?,
                    state: None,
                    limit: CollaborationPageLimit::default(),
                    after_collaboration_id: None,
                },
            }),
        )
        .await?;
        if !matches!(
            read_ok,
            TypedCallResult::Answered {
                reply: CentralCallReply::WorkspaceCollaboration(Envelope { ref body, .. })
            } if matches!(
                body.as_ref(),
                WorkspaceCollaborationResult::Done {
                    answer: WorkspaceCollaborationAnswer::Listed { .. }
                }
            )
        ) {
            return Err(format!("expected Listed without 2FA, got {read_ok:?}").into());
        }
        drop(no_2fa_socket);

        // 2b) Person WITH fresh second-factor: create two workspaces, propose & accept over person link.
        let mut owner = signed::Person::owner(signed::ORGANIZATION, signed::NOW_SECONDS)?;
        owner.second_factor_at = Some(signed::NOW_SECONDS - 30);
        let owner_bearer =
            client_link_bearer(&owner, LinkRoute::Cli, signed::NOW_SECONDS, 300, 600)?;
        let mut owner_socket = client
            .get(&cli_url)
            .upgrade()
            .protocols([
                "switchboard.v1".to_owned(),
                format!("bearer.{owner_bearer}"),
            ])
            .send()
            .await?
            .into_websocket()
            .await?;
        let mut create_ws = async |corr_id: &str,
                                   op_id: &str,
                                   title: &str|
               -> Result<WorkspaceId> {
            let reply = send_person_call(
                &mut owner_socket,
                corr_id,
                CentralCall::CreateOrganizationWorkspace(Envelope {
                    target: org.clone(),
                    body: CreateOrganizationWorkspace {
                        operation_id: op_id.parse::<RequestId>()?,
                        name: WorkspaceCreateName::try_from(title.to_owned())?,
                        description: WorkspaceCreateDescription::try_from("Link test".to_owned())?,
                    },
                }),
            )
            .await?;
            match reply {
                TypedCallResult::Answered {
                    reply:
                        CentralCallReply::CreateOrganizationWorkspace(Envelope {
                            body: CreateOrganizationWorkspaceResult::Created { workspace },
                            ..
                        }),
                } => Ok(workspace.workspace_id),
                other => Err(format!("unexpected workspace create reply: {other:?}").into()),
            }
        };
        let ws_a = create_ws(
            "019f0000-0000-7000-8000-00000000d210",
            "019f0000-0000-7000-8000-00000000d211",
            "Link Alpha",
        )
        .await?;
        let ws_b = create_ws(
            "019f0000-0000-7000-8000-00000000d212",
            "019f0000-0000-7000-8000-00000000d213",
            "Link Beta",
        )
        .await?;

        let proposed = send_person_call(
            &mut owner_socket,
            "019f0000-0000-7000-8000-00000000d214",
            CentralCall::WorkspaceCollaboration(Envelope {
                target: org.clone(),
                body: WorkspaceCollaborationOperation::Propose {
                    request_id: "019f0000-0000-7000-8000-00000000d215".parse()?,
                    proposing_workspace_id: ws_a,
                    peer_workspace_id: ws_b.clone(),
                },
            }),
        )
        .await?;
        let collab_id = match proposed {
            TypedCallResult::Answered {
                reply: CentralCallReply::WorkspaceCollaboration(Envelope { body, .. }),
            } => match *body {
                WorkspaceCollaborationResult::Done {
                    answer: WorkspaceCollaborationAnswer::Proposed { collaboration, .. },
                } => collaboration.collaboration_id().clone(),
                other => {
                    return Err(format!("expected Proposed over person link, got {other:?}").into());
                }
            },
            other => {
                return Err(format!("expected Proposed over person link, got {other:?}").into());
            }
        };
        let accepted = send_person_call(
            &mut owner_socket,
            "019f0000-0000-7000-8000-00000000d216",
            CentralCall::WorkspaceCollaboration(Envelope {
                target: org,
                body: WorkspaceCollaborationOperation::Accept {
                    request_id: "019f0000-0000-7000-8000-00000000d217".parse()?,
                    collaboration_id: collab_id,
                    accepting_workspace_id: ws_b,
                },
            }),
        )
        .await?;
        if !matches!(
            accepted,
            TypedCallResult::Answered {
                reply: CentralCallReply::WorkspaceCollaboration(Envelope { ref body, .. })
            } if matches!(
                body.as_ref(),
                WorkspaceCollaborationResult::Done {
                    answer: WorkspaceCollaborationAnswer::Accepted { collaboration, .. },
                } if collaboration.state() == WorkspaceCollaborationState::Active
            )
        ) {
            return Err(format!("expected Accepted(Active), got {accepted:?}").into());
        }
        drop(owner_socket);
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}
