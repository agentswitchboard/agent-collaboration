//! Shared socket scenarios for Central's production session calls (D57).
use crate::ConformanceResult as Result;
use crate::fixture_link_reader::read_fixture_frame;
use central_link_protocol::{
    CentralCallReply, CentralLinkRpc, CorrelationId, DataFrame, FrameDirection, LinkCallRefusal,
    LinkFrame, MachineLinkCloseCode, TypedCallResult, decode_text, encode_text,
    session_lifecycle_rpc::{EndFleetSessionRpc, EndedSessionsSinceRpc, RegisterFleetSessionRpc},
};
use central_storage::{GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch};
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, EndedSessionCause, EndedSessionsSince,
    OrganizationId, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode, RouterEndCause,
    SessionCreator, SessionKind, SessionSecret, SessionSettlement,
};
use fleet_rpc::Envelope;
use futures_util::SinkExt;
use reqwest_websocket::{Message, WebSocket};
use workspace_ids::{CentralSessionId, SessionRef};

const CORRELATION: &str = "019f0000-0000-7000-8000-000000005301";
const AGENT_SESSION: &str = "typed-session-test";

/// The workspace a session fixture's machine may use, so its sessions can
/// register (R48). Hosts insert it with [`session_workspace_batch`] once the
/// machine is enrolled.
pub const SESSION_WORKSPACE: &str = "019f0000-0000-7000-8000-00000000c5f0";
const SESSION_WORKSPACE_SEEDED_AT: &str = "2030-03-17T17:46:40.000Z";

/// The directory row of [`SESSION_WORKSPACE`] and the enrolled `machine_id`'s
/// active allowance to use it.
pub fn session_workspace_batch(machine_id: &str) -> StatementBatch {
    let mut batch = served_workspace_batch(SESSION_WORKSPACE, machine_id);
    batch
        .statements
        .extend(enrolled_owner_standing(SESSION_WORKSPACE).statements);
    batch
}

/// Active sign-in and machine-use membership for the login fixture's owner.
pub fn enrolled_owner_standing(workspace_id: &str) -> StatementBatch {
    use crate::signin_fixtures::{OWNER, OWNER_SUBJECT, POLICY};
    let mut batch = StatementBatch {
        statements: Vec::new(),
        alarm: central_storage::AlarmUpdate::Unchanged,
    };
    // The machine login fixture is approved by OWNER. Supply the real D92
    // standing independently of its workspace allowance.
    for (sql, args) in [
        (
            "INSERT INTO signin_authorization_floors SELECT id,3,'active',?,0,0,0 FROM signin_organization_identity WHERE true ON CONFLICT(id) DO NOTHING",
            vec![SqlValue::Text(POLICY.into())],
        ),
        (
            "INSERT INTO signin_person_authorization_floors SELECT ?,id,?,4,'active',0,0 FROM signin_organization_identity WHERE true ON CONFLICT(id) DO NOTHING",
            vec![
                SqlValue::Text(OWNER_SUBJECT.into()),
                SqlValue::Text(OWNER.into()),
            ],
        ),
    ] {
        batch.statements.push(GuardedStatement {
            statement: Statement { sql, args },
            expect: RowExpectation::Any,
        });
    }
    batch
        .statements
        .extend(workspace_member_batch(workspace_id, OWNER).statements);
    batch
}

/// The directory row of `workspace_id` and the enrolled `machine_id`'s active allowance to
/// serve it. Distinct workspace ids must differ in their last twelve characters, from which
/// the allowance id is derived.
pub fn served_workspace_batch(workspace_id: &str, machine_id: &str) -> StatementBatch {
    let text = |value: &str| SqlValue::Text(value.to_owned());
    // Workspace names are unique in the directory; the session workspace keeps its own.
    let name = if workspace_id == SESSION_WORKSPACE {
        "Fixture session workspace".to_owned()
    } else {
        format!("Fixture workspace {workspace_id}")
    };
    StatementBatch {
        statements: vec![
            GuardedStatement {
                statement: Statement {
                    sql: "INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?,?,'active',?,?)",
                    args: vec![
                        text(workspace_id),
                        text(&name),
                        text(SESSION_WORKSPACE_SEEDED_AT),
                        text(SESSION_WORKSPACE_SEEDED_AT),
                    ],
                },
                expect: RowExpectation::Exactly(1),
            },
            workspace_allowance(workspace_id, machine_id),
        ],
        alarm: central_storage::AlarmUpdate::Unchanged,
    }
}

/// `person_id`'s active manager membership in [`SESSION_WORKSPACE`], stored as
/// `joinWorkspaceAsOwner` stores it, so the person may approve the workspace's
/// requests (`initiative/D123`). Run it once [`session_workspace_batch`] has created the
/// workspace.
pub fn session_workspace_member_batch(person_id: &str) -> StatementBatch {
    workspace_member_batch(SESSION_WORKSPACE, person_id)
}

/// `person_id`'s active manager membership in an existing `workspace_id`, stored as
/// `joinWorkspaceAsOwner` stores it. The membership id is derived from both ids.
pub fn workspace_member_batch(workspace_id: &str, person_id: &str) -> StatementBatch {
    let text = |value: &str| SqlValue::Text(value.to_owned());
    StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql: "INSERT INTO workspace_members (membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,removed_at,removed_by_person_id,created_at,updated_at) VALUES ('019f0000-0000-7000-8000-'||substr(?2,31,6)||substr(?1,31,6),?2,?1,'workspace_manager','active',1,'owner_self_join',?1,NULL,NULL,?3,?3) ON CONFLICT(workspace_id,person_id) DO UPDATE SET updated_at=excluded.updated_at WHERE workspace_members.role='workspace_manager' AND workspace_members.state='active' AND workspace_members.membership_generation=1",
                args: vec![
                    text(person_id),
                    text(workspace_id),
                    text(SESSION_WORKSPACE_SEEDED_AT),
                ],
            },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: central_storage::AlarmUpdate::Unchanged,
    }
}

/// Another enrolled machine may use [`SESSION_WORKSPACE`] too, once
/// [`session_workspace_batch`] has created it.
pub fn session_workspace_allowance_batch(machine_id: &str) -> StatementBatch {
    StatementBatch {
        statements: vec![workspace_allowance(SESSION_WORKSPACE, machine_id)],
        alarm: central_storage::AlarmUpdate::Unchanged,
    }
}

/// The allowance id is derived from the machine, as the shared allowance
/// fixture derives it, so each machine's row is distinct and repeatable.
fn workspace_allowance(workspace_id: &str, machine_id: &str) -> GuardedStatement {
    let text = |value: &str| SqlValue::Text(value.to_owned());
    GuardedStatement {
        statement: Statement {
            sql: "INSERT INTO login_machine_allowances (allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at) VALUES (substr(?1,25,8)||'-'||substr(?1,33,4)||'-7000-8000-'||substr(?2,25,12),?1,?2,'active','verification-seed','automatic',?3,?3) ON CONFLICT (machine_id,workspace_id) DO UPDATE SET state='active'",
            args: vec![
                text(machine_id),
                text(workspace_id),
                text(SESSION_WORKSPACE_SEEDED_AT),
            ],
        },
        expect: RowExpectation::Exactly(1),
    }
}

pub fn session_records() -> Statement {
    Statement {
        sql: "SELECT central_session_id, session_state, current_agent_session_id FROM actor_machine_sessions ORDER BY central_session_id",
        args: vec![],
    }
}

/// Full persisted fields let refusal tests detect writes that leave the state tag alone.
pub fn session_mutation_records() -> Statement {
    Statement {
        sql: "SELECT * FROM actor_machine_sessions ORDER BY central_session_id",
        args: vec![],
    }
}

pub fn session_identity_records() -> Statement {
    Statement {
        sql: "SELECT * FROM actor_identities ORDER BY actor_id",
        args: vec![],
    }
}

/// Register, end by address, repeat the end, and ask what ended: every stage
/// reads the value the preceding call returned from the owning store.
pub async fn register_end_and_ended_since(
    socket: &mut WebSocket,
    organization: &OrganizationId,
) -> Result<String> {
    let (session_id, registered_address, _) =
        register_session_with_address(socket, organization, AGENT_SESSION).await?;
    let again =
        call::<RegisterFleetSessionRpc>(socket, organization, register(AGENT_SESSION)?).await?;
    if answer::<RegisterFleetSessionRpc>(again, organization)?
        != (RegisterFleetSessionReply::AlreadyRegistered {})
    {
        return Err("a second Initial register of the address was not refused".into());
    }
    let ended =
        call::<EndFleetSessionRpc>(socket, organization, end_address(AGENT_SESSION)?).await?;
    let EndFleetSessionReply::Settled {
        central_session_id,
        address,
        settlement:
            SessionSettlement::Ended {
                cause: EndedSessionCause::EndedForGood {},
                time,
            },
    } = answer::<EndFleetSessionRpc>(ended, organization)?
    else {
        return Err("End did not settle the registered session with its cause".into());
    };
    if central_session_id != session_id || address != registered_address {
        return Err("End by address settled another session".into());
    }
    let repeat = call::<EndFleetSessionRpc>(socket, organization, end(session_id.clone())).await?;
    if !matches!(
        answer::<EndFleetSessionRpc>(repeat, organization)?,
        EndFleetSessionReply::AlreadySettled {
            central_session_id,
            address,
            settlement: SessionSettlement::Ended { time: ref again, .. },
        } if again == &time && central_session_id == session_id && address == registered_address
    ) {
        return Err("a repeated End did not return the stored settlement".into());
    }
    let late =
        call::<RegisterFleetSessionRpc>(socket, organization, register(AGENT_SESSION)?).await?;
    if answer::<RegisterFleetSessionRpc>(late, organization)?
        != (RegisterFleetSessionReply::AddressEnded {})
    {
        return Err("a register of the ended address did not answer AddressEnded".into());
    }
    let page = call::<EndedSessionsSinceRpc>(
        socket,
        organization,
        EndedSessionsSince {
            since: time,
            after: None,
            limit: Default::default(),
        },
    )
    .await?;
    let page = answer::<EndedSessionsSinceRpc>(page, organization)?;
    if page.next.is_some()
        || !matches!(page.sessions.as_slice(), [ended]
            if ended.central_session_id == session_id
                && ended.agent_session_id.as_str() == AGENT_SESSION)
    {
        return Err("ended-since did not list exactly the ended session".into());
    }
    Ok(session_id.as_str().to_owned())
}

/// D111 Option A: once its enrollment has ended, with no End sent, the session
/// is detached and recoverable rather than listed as terminally ended.
pub async fn expect_not_listed_ended(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    session_id: &CentralSessionId,
) -> Result<()> {
    let page = call::<EndedSessionsSinceRpc>(
        socket,
        organization,
        EndedSessionsSince {
            since: "2000-01-01T00:00:00.000Z".to_owned().try_into()?,
            after: None,
            limit: Default::default(),
        },
    )
    .await?;
    let page = answer::<EndedSessionsSinceRpc>(page, organization)?;
    if page
        .sessions
        .iter()
        .any(|ended| &ended.central_session_id == session_id)
    {
        return Err(
            format!("ended-since listed a detached enrollment session as ended: {page:?}").into(),
        );
    }
    Ok(())
}

/// An end for an address central never registered writes nothing (D103 B).
pub async fn end_an_unseen_address(
    socket: &mut WebSocket,
    organization: &OrganizationId,
) -> Result<()> {
    let ended =
        call::<EndFleetSessionRpc>(socket, organization, end_address("never-seen")?).await?;
    if answer::<EndFleetSessionRpc>(ended, organization)?
        != (EndFleetSessionReply::NoSuchSession {})
    {
        return Err("End of an unseen address did not answer NoSuchSession".into());
    }
    Ok(())
}

pub async fn register_session(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    agent_session: &str,
) -> Result<(CentralSessionId, SessionSecret)> {
    let (session, _, secret) =
        register_session_with_address(socket, organization, agent_session).await?;
    Ok((session, secret))
}

async fn register_session_with_address(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    agent_session: &str,
) -> Result<(CentralSessionId, SessionRef, SessionSecret)> {
    let registered =
        call::<RegisterFleetSessionRpc>(socket, organization, register(agent_session)?).await?;
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        secret,
    } = answer::<RegisterFleetSessionRpc>(registered, organization)?
    else {
        return Err("Register did not register the session".into());
    };
    if address.session_id.as_str() != agent_session {
        return Err("Register answered with another agent session".into());
    }
    Ok((central_session_id, address, secret))
}

pub async fn refuse_wrong_session_target(
    socket: &mut WebSocket,
    wrong_target: &OrganizationId,
) -> Result<()> {
    let wrong =
        call::<RegisterFleetSessionRpc>(socket, wrong_target, register(AGENT_SESSION)?).await?;
    expect_refusal(wrong, LinkCallRefusal::WrongTarget)
}

pub enum SessionLinkCall {
    Register,
    End(EndFleetSession),
    EndedSince,
}

#[derive(Clone, Copy)]
pub enum SessionLifecycleStage {
    Register,
    End,
    EndedSince,
}

/// Prepare calls that could reach the organization store if a revoked socket
/// were allowed to reach the service.
pub async fn prepare_session_call(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    operation: SessionLifecycleStage,
) -> Result<SessionLinkCall> {
    match operation {
        SessionLifecycleStage::Register => Ok(SessionLinkCall::Register),
        SessionLifecycleStage::End => {
            let (session_id, _) = register_session(socket, organization, AGENT_SESSION).await?;
            Ok(SessionLinkCall::End(end(session_id)))
        }
        SessionLifecycleStage::EndedSince => Ok(SessionLinkCall::EndedSince),
    }
}

pub async fn refuse_lapsed_session_call(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    lifecycle_call: SessionLinkCall,
) -> Result<()> {
    let correlation = send_session_call(socket, organization, lifecycle_call).await?;
    expect_lapsed_session_call(socket, &correlation, MachineLinkCloseCode::Revoked).await
}

pub async fn send_session_call(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    lifecycle_call: SessionLinkCall,
) -> Result<CorrelationId> {
    match lifecycle_call {
        SessionLinkCall::Register => {
            send_call::<RegisterFleetSessionRpc>(socket, organization, register(AGENT_SESSION)?)
                .await
        }
        SessionLinkCall::End(body) => {
            send_call::<EndFleetSessionRpc>(socket, organization, body).await
        }
        SessionLinkCall::EndedSince => {
            send_call::<EndedSessionsSinceRpc>(
                socket,
                organization,
                EndedSessionsSince {
                    since: "2030-03-17T17:46:40.000Z".to_owned().try_into()?,
                    after: None,
                    limit: Default::default(),
                },
            )
            .await
        }
    }
}

pub async fn expect_lapsed_session_call(
    socket: &mut WebSocket,
    correlation: &CorrelationId,
    cause: MachineLinkCloseCode,
) -> Result<()> {
    expect_refusal(
        read_reply(socket, correlation).await?,
        LinkCallRefusal::AuthorityLapsed { cause },
    )?;
    if !matches!(read_fixture_frame(socket, "session link close").await?, Some(Ok(Message::Close { code, .. }))
        if MachineLinkCloseCode::from_code(code.into()) == Some(cause))
    {
        return Err(format!("expected the original session socket to close with {cause:?}").into());
    }
    Ok(())
}

pub async fn expect_register_refusal(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    reason: LinkCallRefusal,
) -> Result<()> {
    expect_refusal(
        call::<RegisterFleetSessionRpc>(socket, organization, register(AGENT_SESSION)?).await?,
        reason,
    )
}

/// The operator's Initial register of an ordinary session in [`SESSION_WORKSPACE`].
pub fn register(agent_session: &str) -> Result<RegisterFleetSession> {
    Ok(RegisterFleetSession {
        agent_session_id: agent_session.parse()?,
        workspace_id: Some(SESSION_WORKSPACE.parse()?),
        agent_program: fleet_identity_protocol::HarnessKind::Codex,
        session_kind: SessionKind::Ordinary {},
        creator: SessionCreator::RouterOperator {},
        mode: RegisterMode::Initial {},
        title: None,
        working_folder: None,
        summary: None,
    })
}

pub(crate) fn end(session_id: CentralSessionId) -> EndFleetSession {
    EndFleetSession {
        target: EndSessionTarget::CentralId {
            session_id,
            attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
        },
        cause: RouterEndCause::EndedForGood {},
    }
}

fn end_address(agent_session: &str) -> Result<EndFleetSession> {
    Ok(EndFleetSession {
        target: EndSessionTarget::Address {
            agent_session_id: agent_session.parse()?,
        },
        cause: RouterEndCause::EndedForGood {},
    })
}

pub(crate) async fn call<R: CentralLinkRpc<Target = OrganizationId>>(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    body: R::Request,
) -> Result<TypedCallResult<CentralCallReply>> {
    let correlation = send_call::<R>(socket, organization, body).await?;
    read_reply(socket, &correlation)
        .await
        .map_err(|error| format!("{}: {error}", std::any::type_name::<R>()).into())
}

async fn send_call<R: CentralLinkRpc<Target = OrganizationId>>(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    body: R::Request,
) -> Result<CorrelationId> {
    let correlation: CorrelationId = CORRELATION.parse()?;
    let request = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation.clone(),
        request: Box::new(R::request(Envelope {
            target: organization.clone(),
            body,
        })),
    });
    socket
        .send(Message::Text(encode_text(
            &request,
            FrameDirection::ToCentral,
        )?))
        .await?;
    Ok(correlation)
}

pub(crate) async fn read_reply(
    socket: &mut WebSocket,
    expected: &CorrelationId,
) -> Result<TypedCallResult<CentralCallReply>> {
    let text = match read_fixture_frame(socket, "session application frame")
        .await?
        .transpose()?
    {
        Some(Message::Text(text)) => text,
        Some(Message::Close { code, .. }) => {
            return Err(format!("link closed with code {code:?} before session reply").into());
        }
        _ => return Err("expected a typed reply on the original socket".into()),
    };
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = decode_text(&text, FrameDirection::ToRouter)?
    else {
        return Err("expected a CentralCallReply frame".into());
    };
    if &correlation_id != expected {
        return Err("CentralCallReply did not match the call's correlation".into());
    }
    Ok(*result)
}

pub(crate) fn answer<R: CentralLinkRpc<Target = OrganizationId>>(
    result: TypedCallResult<CentralCallReply>,
    organization: &OrganizationId,
) -> Result<R::Reply> {
    match result {
        TypedCallResult::Refused { reason } => {
            Err(format!("expected session answer, got {reason:?}").into())
        }
        TypedCallResult::Answered { reply } => R::take_reply(reply)
            .filter(|envelope| &envelope.target == organization)
            .map(|envelope| envelope.body)
            .ok_or_else(|| "wrong session reply marker or organization".into()),
    }
}

fn expect_refusal(
    observed: TypedCallResult<CentralCallReply>,
    reason: LinkCallRefusal,
) -> Result<()> {
    if observed != (TypedCallResult::Refused { reason }) {
        return Err(format!("expected refusal {reason:?}, got {observed:?}").into());
    }
    Ok(())
}
