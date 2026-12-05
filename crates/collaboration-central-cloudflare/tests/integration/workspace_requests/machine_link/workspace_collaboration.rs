//! Dual-host V1 parity (Workerd WebSocket links):
//! 1) Machine link `/link` refuses `CentralCall::WorkspaceCollaboration` with `LinkCallRefusal::NotPermitted`
//!    and keeps the link healthy for subsequent calls.
//! 2) Person link `/ws/cli` enforces `organization:view` on reads and `workspace:create` + fresh second-factor
//!    on writes, returning full bilateral lifecycle answers on real Workerd DO/SQLite.
use super::fixture::{ConnectedLink, Fixture, MACHINE_ID, ORGANIZATION, receive, send};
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
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    fixture_link_reader::read_fixture_frame,
    signin_fixtures::{
        self as signed,
        person_link::{LinkRoute, client_link_bearer},
    },
};
use fleet_contracts::mail_link::WELCOME_PAGE_SIZE;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use futures_util::SinkExt;
use reqwest_websocket::{Message, RequestBuilderExt, WebSocket};
use serde_json::json;
use std::collections::BTreeSet;
use workspace_ids::{
    ActorIdentityId, CentralSessionId, ChangeId, MachineId, MessageId, PostId, ProjectId,
    RequestId, SessionRef, ThreadId, WorkspaceId,
};
use workspace_model as m;
use workspace_model::central_mail::{MessageBody, MessageSender, NoticeItem};

const WS_FAKE_A: &str = "019f0000-0000-7000-8000-00000000e101";
const WS_FAKE_B: &str = "019f0000-0000-7000-8000-00000000e102";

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
    let Some(message) = read_fixture_frame(socket, "workerd person collaboration reply").await?
    else {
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
async fn workerd_machine_link_refuses_workspace_collaboration_and_person_link_enforces_auth()
-> Result<()> {
    let fixture = Fixture::with_production_dispatcher_and_empty_directory().await?;
    let observed = async {
        let org: OrganizationId = ORGANIZATION.to_owned().try_into()?;

        // Part 1: Machine link `/link` MUST refuse CentralCall::WorkspaceCollaboration with NotPermitted.
        let mut machine_link = ConnectedLink::open(&fixture).await?;
        let corr: CorrelationId = "019f0000-0000-7000-8000-00000000e201".parse()?;
        send(
            &mut machine_link.socket,
            &DataFrame::CallCentral {
                correlation_id: corr.clone(),
                request: Box::new(CentralCall::WorkspaceCollaboration(Envelope {
                    target: org.clone(),
                    body: WorkspaceCollaborationOperation::Propose {
                        request_id: "019f0000-0000-7000-8000-00000000e202".parse()?,
                        proposing_workspace_id: WS_FAKE_A.parse()?,
                        peer_workspace_id: WS_FAKE_B.parse()?,
                    },
                })),
            },
        )
        .await?;
        let reply = receive(&mut machine_link.socket).await?;
        let expected_refusal = DataFrame::CentralCallReply {
            correlation_id: corr,
            result: Box::new(TypedCallResult::Refused {
                reason: LinkCallRefusal::NotPermitted,
            }),
        };
        if reply != expected_refusal {
            return Err(format!("expected NotPermitted on machine link, got {reply:?}").into());
        }
        // Machine socket remains open and healthy for subsequent frames.
        let ping_text = encode_text(&LinkFrame::Ping, FrameDirection::ToCentral)?;
        machine_link.socket.send(Message::Text(ping_text)).await?;
        let Some(pong_msg) =
            read_fixture_frame(&mut machine_link.socket, "machine link pong").await?
        else {
            return Err("machine socket closed after ping".into());
        };
        let Message::Text(pong_text) = pong_msg? else {
            return Err("expected pong text frame".into());
        };
        let decoded_pong = decode_text(&pong_text, FrameDirection::ToRouter)?;
        if decoded_pong != LinkFrame::Pong {
            return Err(format!("expected Pong, got {decoded_pong:?}").into());
        }
        machine_link.close().await?;

        // Part 2: Deliver person/org authorization floors to private sign-in origin.
        for floor in [
            json!({
                "kind": "organization",
                "organizationId": ORGANIZATION,
                "revision": 3,
                "state": "active",
                "permissionPolicyDigest": signed::POLICY
            }),
            json!({
                "kind": "person",
                "organizationId": ORGANIZATION,
                "personId": signed::OWNER,
                "subjectId": signed::OWNER_SUBJECT,
                "revision": 4,
                "state": "active"
            }),
        ] {
            let status = fixture
                .client
                .post(format!(
                    "{}/internal/organization-authorization-revisions",
                    fixture.host.signin_origin()
                ))
                .json(&floor)
                .send()
                .await?
                .status();
            if !status.is_success() {
                return Err(format!("floor revision failed with HTTP {status}").into());
            }
        }

        let cli_url = format!(
            "{}/v1/organizations/{ORGANIZATION}/ws/cli",
            fixture.host.public_origin()
        );

        // 2a) Person WITHOUT fresh second-factor: write refused (NotPermitted), read succeeds.
        let mut no_2fa = signed::Person::owner(ORGANIZATION, signed::NOW_SECONDS)?;
        no_2fa.second_factor_at = None;
        let no_2fa_bearer =
            client_link_bearer(&no_2fa, LinkRoute::Cli, signed::NOW_SECONDS, 300, 600)?;
        let mut no_2fa_socket = fixture
            .client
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
            "019f0000-0000-7000-8000-00000000e203",
            CentralCall::WorkspaceCollaboration(Envelope {
                target: org.clone(),
                body: WorkspaceCollaborationOperation::Propose {
                    request_id: "019f0000-0000-7000-8000-00000000e204".parse()?,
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
            "019f0000-0000-7000-8000-00000000e205",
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
        let _ = no_2fa_socket
            .close(reqwest_websocket::CloseCode::Normal, None)
            .await;

        // 2b) Person WITH fresh second-factor: create workspaces, propose & accept on Workerd!
        let mut owner = signed::Person::owner(ORGANIZATION, signed::NOW_SECONDS)?;
        owner.second_factor_at = Some(signed::NOW_SECONDS - 30);
        let owner_bearer =
            client_link_bearer(&owner, LinkRoute::Cli, signed::NOW_SECONDS, 300, 600)?;
        let mut owner_socket = fixture
            .client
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
        let mut create_ws =
            async |corr_id: &str, op_id: &str, title: &str| -> Result<WorkspaceId> {
                let reply = send_person_call(
                    &mut owner_socket,
                    corr_id,
                    CentralCall::CreateOrganizationWorkspace(Envelope {
                        target: org.clone(),
                        body: CreateOrganizationWorkspace {
                            operation_id: op_id.parse::<RequestId>()?,
                            name: WorkspaceCreateName::try_from(title.to_owned())?,
                            description: WorkspaceCreateDescription::try_from(
                                "Workerd link test".to_owned(),
                            )?,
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
            "019f0000-0000-7000-8000-00000000e210",
            "019f0000-0000-7000-8000-00000000e211",
            "Workerd Alpha",
        )
        .await?;
        let ws_b = create_ws(
            "019f0000-0000-7000-8000-00000000e212",
            "019f0000-0000-7000-8000-00000000e213",
            "Workerd Beta",
        )
        .await?;

        let proposed = send_person_call(
            &mut owner_socket,
            "019f0000-0000-7000-8000-00000000e214",
            CentralCall::WorkspaceCollaboration(Envelope {
                target: org.clone(),
                body: WorkspaceCollaborationOperation::Propose {
                    request_id: "019f0000-0000-7000-8000-00000000e215".parse()?,
                    proposing_workspace_id: ws_a.clone(),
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
                    return Err(format!(
                        "expected Proposed over Workerd person link, got {other:?}"
                    )
                    .into());
                }
            },
            other => {
                return Err(
                    format!("expected Proposed over Workerd person link, got {other:?}").into(),
                );
            }
        };
        let accepted = send_person_call(
            &mut owner_socket,
            "019f0000-0000-7000-8000-00000000e216",
            CentralCall::WorkspaceCollaboration(Envelope {
                target: org,
                body: WorkspaceCollaborationOperation::Accept {
                    request_id: "019f0000-0000-7000-8000-00000000e217".parse()?,
                    collaboration_id: collab_id,
                    accepting_workspace_id: ws_b.clone(),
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
        let governance_rows = fixture.runtime()
            .read(Statement {
                sql: "SELECT (SELECT COUNT(*) FROM workspace_collaborations WHERE state = 'active'),
                             (SELECT COUNT(*) FROM approval_requests)",
                args: vec![],
            })
            .await?;
        let expected = [vec![SqlValue::Integer(1.try_into()?), SqlValue::Integer(0.try_into()?)]];
        if governance_rows.rows != expected {
            return Err("Person acceptance must store one active collaboration and no runtime approvals".into());
        }
        let _ = owner_socket
            .close(reqwest_websocket::CloseCode::Normal, None)
            .await;

        // Part 3: Drive a 252-row mixed blocked/eligible welcome backlog (row #1 blocked by CP3 +
        // 251 eligible rows) through the real Workerd production machine WebSocket loop
        // (`workspace_machine_link_io.rs`), proving row 251+ is delivered and the blocked row never is.
        let machine_id: MachineId = MACHINE_ID.parse()?;
        let now_ts = chrono::DateTime::from_timestamp(signed::NOW_SECONDS, 0)
            .ok_or("invalid fixture timestamp")?;
        let now_str = now_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let window_end_str = (now_ts + chrono::Duration::hours(24))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let target_session = SessionRef {
            machine_id: machine_id.clone(),
            session_id: "ws-welcome-b".to_owned().try_into()?,
        };
        let recipient_actor: ActorIdentityId = "019f0000-0000-7000-8000-00000000e301".parse()?;
        let central_session_id: CentralSessionId = "019f0000-0000-7000-8000-00000000e302".parse()?;
        let allowance_id: WorkspaceId = "019f0000-0000-7000-8000-00000000e303".parse()?;
        let change_req_id: WorkspaceId = "019f0000-0000-7000-8000-00000000e304".parse()?;

        let seed_session = fixture
            .runtime()
            .run_batch(StatementBatch {
                statements: vec![
                    GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO login_machine_allowances (allowance_id, machine_id, workspace_id, state, change_request_id, change_origin, created_at, updated_at) VALUES (?, ?, ?, 'active', ?, 'person', ?, ?)",
                            args: vec![
                                SqlValue::Text(allowance_id.to_string()),
                                SqlValue::Text(machine_id.to_string()),
                                SqlValue::Text(ws_b.to_string()),
                                SqlValue::Text(change_req_id.to_string()),
                                SqlValue::Text(now_str.clone()),
                                SqlValue::Text(now_str.clone()),
                            ],
                        },
                        expect: RowExpectation::Exactly(1),
                    },
                    GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO actor_identities (actor_id, actor_kind, notice_cadence, created_at, updated_at) VALUES (?, 'session', 'm15', ?, ?)",
                            args: vec![
                                SqlValue::Text(central_session_id.to_string()),
                                SqlValue::Text(now_str.clone()),
                                SqlValue::Text(now_str.clone()),
                            ],
                        },
                        expect: RowExpectation::Exactly(1),
                    },
                    GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO actor_machine_sessions (central_session_id, launch_machine_id, launch_enrollment_id, launch_agent_session_id, current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation, workspace_id, agent_program, session_kind, creator_kind, creator_actor_id, secret_hash, secret_binding_state, session_state, registered_at, settled_cause, settled_at, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?2, ?3, ?4, 1, ?5, 'codex', 'ordinary', 'operator', NULL, 'QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI', 'confirmed', 'active', ?6, NULL, NULL, ?7, ?8)",
                            args: vec![
                                SqlValue::Text(central_session_id.to_string()),
                                SqlValue::Text(machine_id.to_string()),
                                SqlValue::Text(fixture.enrollment.as_str().to_owned()),
                                SqlValue::Text(target_session.session_id.as_str().to_owned()),
                                SqlValue::Text(ws_b.to_string()),
                                SqlValue::Text(now_str.clone()),
                                SqlValue::Text(now_str.clone()),
                                SqlValue::Text(now_str.clone()),
                            ],
                        },
                        expect: RowExpectation::Exactly(1),
                    },
                ],
                alarm: AlarmUpdate::Unchanged,
            })
            .await?;
        if !matches!(seed_session, BatchOutcome::Applied { .. }) {
            return Err("failed to seed Workerd welcome-backlog session".into());
        }

        let sender_json = serde_json::to_string(&MessageSender::Central)?;
        let target_json = serde_json::to_string(&target_session)?;
        let blocked_id: MessageId = uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            u64::try_from(signed::NOW_SECONDS + 1)?,
            0,
        ))
        .to_string()
        .parse()?;
        let uninvited_thread: ThreadId = "019f0000-0000-7000-8000-00000000e310".parse()?;
        let blocked_change: ChangeId = "019f0000-0000-7000-8000-00000000e311".parse()?;
        let blocked_post: PostId = "019f0000-0000-7000-8000-00000000e312".parse()?;
        let blocked_body = serde_json::to_string(&MessageBody::Notice {
            items: vec![NoticeItem {
                workspace_id: ws_a.clone(),
                thread_id: Some(uninvited_thread.clone()),
                change_id: blocked_change.clone(),
                position: m::ChangePosition::try_from(1_u64)?,
                item: m::ItemRef::Post(blocked_post),
                actor: recipient_actor.clone(),
                event: m::ChangeEvent::Posted,
            }],
        })?;
        let mut statements = Vec::with_capacity(WELCOME_PAGE_SIZE + 2);
        statements.push(GuardedStatement {
            statement: Statement {
                sql: "INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,body,state,source_change_id,recipient_actor,source_workspace_id,source_thread_id,created_at,updated_at,delivery_window_ends_at) VALUES (?,?,?,?,'notice',?,'queued',?,?,?,?,?,?,?)",
                args: vec![
                    SqlValue::Text(blocked_id.to_string()),
                    SqlValue::Text(sender_json.clone()),
                    SqlValue::Text(machine_id.to_string()),
                    SqlValue::Text(target_json.clone()),
                    SqlValue::Text(blocked_body),
                    SqlValue::Text(blocked_change.to_string()),
                    SqlValue::Text(recipient_actor.to_string()),
                    SqlValue::Text(ws_a.to_string()),
                    SqlValue::Text(uninvited_thread.to_string()),
                    SqlValue::Text(now_str.clone()),
                    SqlValue::Text(now_str.clone()),
                    SqlValue::Text(window_end_str.clone()),
                ],
            },
            expect: RowExpectation::Exactly(1),
        });

        let mut eligible_ids = Vec::with_capacity(WELCOME_PAGE_SIZE + 1);
        let base_secs = u64::try_from(signed::NOW_SECONDS + 60)?;
        for idx in 0..(WELCOME_PAGE_SIZE + 1) {
            let msg_id: MessageId = uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
                uuid::NoContext,
                base_secs + u64::try_from(idx / 500)?,
                u32::try_from((idx % 500) * 1_000_000)?,
            ))
            .to_string()
            .parse()?;
            let change_id: ChangeId = format!("019f0000-0000-7000-8000-00000003{idx:04x}").parse()?;
            let project_id: ProjectId = format!("019f0000-0000-7000-8000-00000004{idx:04x}").parse()?;
            let body = serde_json::to_string(&MessageBody::Notice {
                items: vec![NoticeItem {
                    workspace_id: ws_b.clone(),
                    thread_id: None,
                    change_id: change_id.clone(),
                    position: m::ChangePosition::try_from(1_u64)?,
                    item: m::ItemRef::Project(project_id),
                    actor: recipient_actor.clone(),
                    event: m::ChangeEvent::Created,
                }],
            })?;
            statements.push(GuardedStatement {
                statement: Statement {
                    sql: "INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,body,state,source_change_id,recipient_actor,source_workspace_id,source_thread_id,created_at,updated_at,delivery_window_ends_at) VALUES (?,?,?,?,'notice',?,'queued',?,?,?,NULL,?,?,?)",
                    args: vec![
                        SqlValue::Text(msg_id.to_string()),
                        SqlValue::Text(sender_json.clone()),
                        SqlValue::Text(machine_id.to_string()),
                        SqlValue::Text(target_json.clone()),
                        SqlValue::Text(body),
                        SqlValue::Text(change_id.to_string()),
                        SqlValue::Text(recipient_actor.to_string()),
                        SqlValue::Text(ws_b.to_string()),
                        SqlValue::Text(now_str.clone()),
                        SqlValue::Text(now_str.clone()),
                        SqlValue::Text(window_end_str.clone()),
                    ],
                },
                expect: RowExpectation::Exactly(1),
            });
            eligible_ids.push(msg_id);
        }
        for chunk in statements.chunks(100) {
            let applied = fixture
                .runtime()
                .run_batch(StatementBatch {
                    statements: chunk.to_vec(),
                    alarm: AlarmUpdate::Unchanged,
                })
                .await?;
            if !matches!(applied, BatchOutcome::Applied { .. }) {
                return Err("failed to seed Workerd welcome backlog".into());
            }
        }

        let mut welcome_link = ConnectedLink::open(&fixture).await?;
        let mut delivered = Vec::with_capacity(eligible_ids.len());
        for _ in 0..eligible_ids.len() {
            match receive(&mut welcome_link.socket).await? {
                DataFrame::Deliver { message, .. } => {
                    delivered.push(message.message_id().clone());
                }
                other => {
                    return Err(format!(
                        "expected Deliver frame on Workerd welcome backlog, got {other:?}"
                    )
                    .into());
                }
            }
        }
        // Confirm zero extra Deliver frames (neither blocked_id nor duplicates) precede Pong.
        let ping_text = encode_text(&LinkFrame::Ping, FrameDirection::ToCentral)?;
        welcome_link.socket.send(Message::Text(ping_text)).await?;
        let Some(pong_msg) =
            read_fixture_frame(&mut welcome_link.socket, "workerd welcome pong").await?
        else {
            return Err("workerd welcome socket closed after ping".into());
        };
        let Message::Text(pong_text) = pong_msg? else {
            return Err("expected pong text frame".into());
        };
        if decode_text(&pong_text, FrameDirection::ToRouter)? != LinkFrame::Pong {
            return Err("expected Pong after 251 Deliver frames on Workerd".into());
        }
        if delivered.contains(&blocked_id) {
            return Err(
                "blocked cross-workspace row was delivered over Workerd machine WebSocket".into(),
            );
        }
        let unique: BTreeSet<_> = delivered.iter().cloned().collect();
        if unique.len() != eligible_ids.len() || delivered != eligible_ids {
            return Err(format!(
                "Workerd machine WebSocket welcome backlog mismatch: got {} ({} unique), expected {}",
                delivered.len(),
                unique.len(),
                eligible_ids.len()
            )
            .into());
        }
        welcome_link.close().await?;
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}
