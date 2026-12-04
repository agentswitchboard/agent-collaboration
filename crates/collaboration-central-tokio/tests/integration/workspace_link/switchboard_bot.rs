//! Dual-host V2 parity (Tokio WebSocket links):
//! 1) Machine link `/link` refuses `CentralCall::SwitchboardBot` with `LinkCallRefusal::NotPermitted`
//!    and keeps the socket healthy for subsequent frames.
//! 2) Person link `/ws/cli` enforces `organization:view` on reads and `workspace:create` + fresh
//!    second-factor on writes, returning full Switchboard bot lifecycle answers when authorized.
use super::{receive, send, signed, start_fixture};
use central_link_protocol::{
    CentralCall, CentralCallReply, CorrelationId, DataFrame, FrameDirection, LinkCallRefusal,
    LinkFrame, TypedCallResult, decode_text, encode_text,
    person_link_rpc::{
        ApprovalOriginKind, BotApprovalState, BotHarnessSubmission, CollaborationPageLimit,
        CreateOrganizationWorkspace, CreateOrganizationWorkspaceResult, SwitchboardBotAnswer,
        SwitchboardBotOperation, SwitchboardBotResult, WorkspaceCreateDescription,
        WorkspaceCreateName,
    },
};
use central_storage::{SqlValue, Statement};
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

const WS_FAKE: &str = "019f0000-0000-7000-8000-00000000f101";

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
    socket
        .send(Message::Text(encode_text(
            &frame,
            FrameDirection::ToCentral,
        )?))
        .await?;
    let Some(message) = read_fixture_frame(socket, "person bot reply").await? else {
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
async fn machine_link_refuses_switchboard_bot_as_not_permitted_and_person_link_enforces_auth()
-> Result<()> {
    let fixture = start_fixture().await?;
    let observed = async {
        // 1. Machine link `/link` MUST refuse CentralCall::SwitchboardBot with NotPermitted.
        let mut machine_socket = fixture.connect().await?;
        let _welcome = receive(&mut machine_socket).await?;
        let org: OrganizationId = signed::ORGANIZATION.to_owned().try_into()?;
        let corr: CorrelationId = "019f0000-0000-7000-8000-00000000f201".parse()?;
        send(
            &mut machine_socket,
            &LinkFrame::Data(DataFrame::CallCentral {
                correlation_id: corr.clone(),
                request: Box::new(CentralCall::SwitchboardBot(Envelope {
                    target: org.clone(),
                    body: SwitchboardBotOperation::RegisterBot {
                        request_id: "019f0000-0000-7000-8000-00000000f202".parse()?,
                        home_workspaces: vec![WS_FAKE.parse()?],
                        display_name: "Blocked Machine Bot".to_owned().try_into()?,
                        harness_kind: BotHarnessSubmission::PiDurable,
                    },
                })),
            }),
        )
        .await?;
        let reply = receive(&mut machine_socket).await?;
        if reply
            != LinkFrame::Data(DataFrame::CentralCallReply {
                correlation_id: corr,
                result: Box::new(TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                }),
            })
        {
            return Err(format!("expected NotPermitted on machine link, got {reply:?}").into());
        }
        send(&mut machine_socket, &LinkFrame::Ping).await?;
        if receive(&mut machine_socket).await? != LinkFrame::Pong {
            return Err("machine socket did not stay healthy after bot refusal".into());
        }
        machine_socket
            .close(reqwest_websocket::CloseCode::Normal, None)
            .await?;

        // 2. Person link `/ws/cli` enforces auth & fresh 2FA on SwitchboardBot.
        let runtime = fixture.host.central(&org).await?;
        seed_person_floors(runtime.as_ref()).await?;

        let mut no_2fa_person = signed::Person::owner(signed::ORGANIZATION, signed::NOW_SECONDS)?;
        no_2fa_person.second_factor_at = None;
        let no_2fa_bearer = client_link_bearer(
            &no_2fa_person,
            LinkRoute::Cli,
            signed::NOW_SECONDS,
            300,
            600,
        )?;
        let mut no_2fa_socket = fixture
            .client()?
            .get(format!(
                "{}/v1/organizations/{}/ws/cli",
                fixture.origin(),
                signed::ORGANIZATION
            ))
            .upgrade()
            .protocols([
                "switchboard.v1".to_owned(),
                format!("bearer.{no_2fa_bearer}"),
            ])
            .send()
            .await?
            .into_websocket()
            .await?;

        // Read succeeds with organization:view even without fresh 2FA.
        let list_reply = send_person_call(
            &mut no_2fa_socket,
            "019f0000-0000-7000-8000-00000000f210",
            CentralCall::SwitchboardBot(Envelope {
                target: org.clone(),
                body: SwitchboardBotOperation::ListBots {
                    workspace_id: None,
                    state: None,
                    limit: CollaborationPageLimit::default(),
                    after_bot_id: None,
                },
            }),
        )
        .await?;
        if !matches!(
            list_reply,
            TypedCallResult::Answered {
                reply: CentralCallReply::SwitchboardBot(ref env)
            } if matches!(
                env.body.as_ref(),
                SwitchboardBotResult::Done {
                    answer: SwitchboardBotAnswer::BotsListed { .. }
                }
            )
        ) {
            return Err(format!("expected BotsListed, got {list_reply:?}").into());
        }

        // Write without fresh 2FA is refused with NotPermitted.
        let write_refused = send_person_call(
            &mut no_2fa_socket,
            "019f0000-0000-7000-8000-00000000f211",
            CentralCall::SwitchboardBot(Envelope {
                target: org.clone(),
                body: SwitchboardBotOperation::RegisterBot {
                    request_id: "019f0000-0000-7000-8000-00000000f212".parse()?,
                    home_workspaces: vec![WS_FAKE.parse()?],
                    display_name: "No 2FA Bot".to_owned().try_into()?,
                    harness_kind: BotHarnessSubmission::PiDurable,
                },
            }),
        )
        .await?;
        if !matches!(
            write_refused,
            TypedCallResult::Refused {
                reason: LinkCallRefusal::NotPermitted
            }
        ) {
            return Err(format!("expected NotPermitted without 2FA, got {write_refused:?}").into());
        }

        // Fresh 2FA person creates workspace and registers bot end-to-end.
        let mut full_person = signed::Person::owner(signed::ORGANIZATION, signed::NOW_SECONDS)?;
        full_person.second_factor_at = Some(signed::NOW_SECONDS - 10);
        let full_bearer =
            client_link_bearer(&full_person, LinkRoute::Cli, signed::NOW_SECONDS, 300, 600)?;
        let mut full_socket = fixture
            .client()?
            .get(format!(
                "{}/v1/organizations/{}/ws/cli",
                fixture.origin(),
                signed::ORGANIZATION
            ))
            .upgrade()
            .protocols(["switchboard.v1".to_owned(), format!("bearer.{full_bearer}")])
            .send()
            .await?
            .into_websocket()
            .await?;

        let ws_reply = send_person_call(
            &mut full_socket,
            "019f0000-0000-7000-8000-00000000f220",
            CentralCall::CreateOrganizationWorkspace(Envelope {
                target: org.clone(),
                body: CreateOrganizationWorkspace {
                    operation_id: "019f0000-0000-7000-8000-00000000f221".parse()?,
                    name: WorkspaceCreateName::try_from("Bot WS".to_owned())?,
                    description: WorkspaceCreateDescription::try_from(String::new())?,
                },
            }),
        )
        .await?;
        let TypedCallResult::Answered {
            reply: CentralCallReply::CreateOrganizationWorkspace(ws_env),
        } = ws_reply
        else {
            return Err(format!("expected CreateOrganizationWorkspace, got {ws_reply:?}").into());
        };
        let CreateOrganizationWorkspaceResult::Created { workspace } = ws_env.body else {
            return Err(format!("expected Created, got {:?}", ws_env.body).into());
        };

        let bot_reply = send_person_call(
            &mut full_socket,
            "019f0000-0000-7000-8000-00000000f222",
            CentralCall::SwitchboardBot(Envelope {
                target: org.clone(),
                body: SwitchboardBotOperation::RegisterBot {
                    request_id: "019f0000-0000-7000-8000-00000000f223".parse()?,
                    home_workspaces: vec![workspace.workspace_id.clone()],
                    display_name: "WS Bot".to_owned().try_into()?,
                    harness_kind: BotHarnessSubmission::OssHarness,
                },
            }),
        )
        .await?;
        let TypedCallResult::Answered { reply: CentralCallReply::SwitchboardBot(registered) } = bot_reply else {
            return Err(format!("expected RegisterBot reply, got {bot_reply:?}").into());
        };
        let SwitchboardBotResult::Done { answer: SwitchboardBotAnswer::Registered { bot, .. } } = *registered.body else {
            return Err(format!("expected Registered, got {:?}", registered.body).into());
        };
        let session_reply = send_person_call(
            &mut full_socket,
            "019f0000-0000-7000-8000-00000000f224",
            CentralCall::SwitchboardBot(Envelope {
                target: org.clone(),
                body: SwitchboardBotOperation::StartInternalSession {
                    request_id: "019f0000-0000-7000-8000-00000000f225".parse()?,
                    bot_id: bot.bot_id().clone(),
                },
            }),
        ).await?;
        let TypedCallResult::Answered { reply: CentralCallReply::SwitchboardBot(started) } = session_reply else {
            return Err(format!("expected StartInternalSession reply, got {session_reply:?}").into());
        };
        let SwitchboardBotResult::Done { answer: SwitchboardBotAnswer::InternalSessionStarted { session, .. } } = *started.body else {
            return Err(format!("expected InternalSessionStarted, got {:?}", started.body).into());
        };

        let store = runtime.runtime().statement_host();
        let read_runtime_approvals = || store.read(Statement {
            sql: "SELECT approval.approval_row_id, approval.workspace_id, approval.origin_kind, approval.machine_id, details.bot_id, details.bot_session_id, details.summary, details.state
                  FROM approval_requests AS approval
                  LEFT JOIN switchboard_bot_approval_requests AS details ON details.approval_request_id = approval.approval_row_id
                  ORDER BY approval.approval_row_id",
            args: vec![],
        });
        let summary = "Approve bot deployment";
        let request_id: workspace_ids::RequestId = "019f0000-0000-7000-8000-00000000f228".parse()?;
        let raise_approval = SwitchboardBotOperation::RaiseBotApproval {
            request_id: request_id.clone(),
            bot_id: bot.bot_id().clone(),
            bot_session_id: Some(session.bot_session_id().clone()),
            summary: summary.to_owned().try_into()?,
        };

        let refused = send_person_call(
            &mut no_2fa_socket,
            "019f0000-0000-7000-8000-00000000f226",
            CentralCall::SwitchboardBot(Envelope {
                target: org.clone(),
                body: raise_approval.clone(),
            }),
        ).await?;
        if refused != (TypedCallResult::Refused { reason: LinkCallRefusal::NotPermitted }) {
            return Err(format!("expected NotPermitted for a bot raise without 2FA, got {refused:?}").into());
        }
        if !read_runtime_approvals().await?.rows.is_empty() {
            return Err("the refused bot raise wrote runtime approval provenance".into());
        }
        no_2fa_socket
            .close(reqwest_websocket::CloseCode::Normal, None)
            .await?;

        let approval_reply = send_person_call(
            &mut full_socket,
            "019f0000-0000-7000-8000-00000000f227",
            CentralCall::SwitchboardBot(Envelope {
                target: org.clone(),
                body: raise_approval,
            }),
        ).await?;
        let TypedCallResult::Answered {
            reply: CentralCallReply::SwitchboardBot(raised),
        } = approval_reply else {
            return Err(format!("expected RaiseBotApproval reply, got {approval_reply:?}").into());
        };
        let SwitchboardBotResult::Done {
            answer: SwitchboardBotAnswer::ApprovalRaised { request_id: echoed_request_id, approval },
        } = *raised.body else {
            return Err(format!("expected ApprovalRaised, got {:?}", raised.body).into());
        };
        if echoed_request_id != request_id
            || approval.origin_kind() != ApprovalOriginKind::SwitchboardBot
            || approval.workspace_id() != &workspace.workspace_id
            || approval.machine_id().is_some()
            || approval.bot_id() != bot.bot_id()
            || approval.bot_session_id() != Some(session.bot_session_id())
            || approval.summary().as_str() != summary
            || approval.state() != BotApprovalState::Waiting
        {
            return Err(format!("unexpected bot approval provenance: {approval:?}").into());
        }

        let rows = read_runtime_approvals().await?.rows;
        let expected = vec![vec![
            SqlValue::Text(approval.approval_request_id().to_string()),
            SqlValue::Text(workspace.workspace_id.to_string()),
            SqlValue::Text("switchboard_bot".to_owned()),
            SqlValue::Null,
            SqlValue::Text(bot.bot_id().to_string()),
            SqlValue::Text(session.bot_session_id().to_string()),
            SqlValue::Text(summary.to_owned()),
            SqlValue::Text("waiting".to_owned()),
        ]];
        if rows != expected {
            return Err(format!("expected one owning runtime approval with bot details, got {rows:?}").into());
        }
        full_socket
            .close(reqwest_websocket::CloseCode::Normal, None)
            .await?;
        let mut machine_socket = fixture.connect().await?;
        let _welcome = receive(&mut machine_socket).await?;
        collaboration_central_conformance::switchboard_bot_session_scenario::check_bot_ids_on_machine_link(
            &mut machine_socket, (&org, super::INSTALLATION.parse()?, workspace.workspace_id),
            (bot.bot_id(), session.bot_session_id()),
            async |statement| store.read(statement).await,
            async |batch| store.run_batch(batch).await,
        ).await?;
        machine_socket.close(reqwest_websocket::CloseCode::Normal, None).await?;
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}
