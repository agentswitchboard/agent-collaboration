//! A signed-in Owner's `CreateSession` (`workspace-collaboration/DEL-04`, D8):
//! 1. A Person without the Owner witness, and an Owner who is not an active
//!    member, are refused `NotPermitted` before any machine is asked.
//! 2. An active member Owner's create registers a session recorded as created
//!    by that person.
//! 3. In flight, after the grant reaches the machine and before it registers:
//!    the Owner leaving, the Owner leaving and rejoining, and the machine's
//!    allowance withdrawn and allowed again each make the registration refuse,
//!    writing no session.
//! 4. After the machine registers and before Central answers the Owner
//!    (`data-and-access-spec` DA-R5 final handoff): the Owner leaving, or
//!    leaving and rejoining, answers `NotPermitted`, and the Owner's Person
//!    link expiring reconnects it; none discloses the session, which stays
//!    committed.
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, LinkCallRefusal, LinkFrame, MacCall, MacCallKind,
    MacLinkRpc, PersonLinkCloseCode, TypedCallResult,
    person_link_rpc::MachineAllowanceState,
    session_create_rpc::{
        CreateRemoteSessionRefusal, CreateRemoteSessionReply, CreateRemoteSessionRequest,
        CreateSessionRpc, CreateSessionTarget, ExecuteCreateSession, ExecuteCreateSessionReply,
        ExecuteCreateSessionRpc, RemoteCreateCreator, RemoteProviderEndpoint, RemoteSessionAccess,
    },
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::{
    HarnessKind, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode,
    RegisterSessionRefusal, SessionCreator, SessionKind,
};
use fleet_rpc::Envelope;
use reqwest_websocket::{Message, WebSocket};

use super::{
    PortableSessionFixture, call_central, connect_ready_machine, install_owner_and_member_floors,
    member_with_fresh_2fa,
    owner_membership_fencing::add_second_manager,
    owner_witness::{join_as_owner, leave_workspace, receive_person_result, send_person_call},
    post_issuance_standing::{call_person_set_allowance, owner_with_machine_management_2fa},
    send_machine_frame, text, uuid_key,
};
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::receive_frame,
    fixture_link_reader::read_fixture_frame,
    signin_fixtures::{OWNER, Person},
};

/// How long the Owner's Person links stay current: their snapshot lifetime,
/// the shorter of the two lifetimes they connect with. Shorter than
/// Central's 30-second `CallMac(CreateSession)` wait, so the link can expire
/// while the machine's answer is still awaited.
const OWNER_LINK_SECONDS: u64 = 20;

/// What happens to the Owner's standing while the create is in flight.
#[derive(Clone, Copy, Debug)]
enum InFlightChange {
    None,
    OwnerLeaves,
    OwnerLeavesAndRejoins,
    AllowanceWithdrawnAndRestored,
    /// The clock passes the Owner's Person link expiry.
    PersonLinkExpired,
    /// Sign-in raises the Owner's person floor; the workspace membership
    /// keeps its generation.
    PersonFloorRaised,
}

/// Whether the change lands before the machine registers or after it
/// registered and before Central answers the Owner.
#[derive(Clone, Copy, Debug)]
enum ChangeLands {
    BeforeRegistration,
    AfterRegistration,
}

pub async fn run_person_create_session_fencing(
    fixture: &mut impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    install_owner_and_member_floors(fixture, 1, 1).await?;
    let mut machine = connect_ready_machine(
        fixture,
        &fixture.machine_a()?,
        &[MacCallKind::CreateSession],
    )
    .await?;
    let owner = owner_with_machine_management_2fa(&org, fixture.now_seconds())?;
    let link_seconds = i64::try_from(OWNER_LINK_SECONDS)?;
    let mut owner_sock = fixture.connect_person(&owner, link_seconds, 600).await?;
    let mut standing_sock = fixture.connect_person(&owner, link_seconds, 600).await?;

    // 1. No Owner witness: refused before any machine is asked.
    let mut member_sock = fixture
        .connect_person(
            &member_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    expect_not_permitted(fixture, &mut member_sock, 0xe901).await?;

    // 2. An active member Owner creates a session recorded as theirs.
    let mut in_flight = InFlight {
        owner_sock: &mut owner_sock,
        standing_sock: &mut standing_sock,
        machine: &mut machine,
    };
    let created = in_flight
        .create_through(
            fixture,
            "owner-created",
            0xe910,
            InFlightChange::None,
            ChangeLands::BeforeRegistration,
        )
        .await?;
    expect_answer_mirrors_registration(&mut in_flight, &created).await?;
    let RegisterFleetSessionReply::Registered {
        central_session_id, ..
    } = created.registered
    else {
        return Err(format!(
            "expected the member Owner's create to register, got {:?}",
            created.registered
        )
        .into());
    };
    expect_person_session(fixture, &central_session_id).await?;

    // 3. In-flight changes register nothing.
    add_second_manager(fixture, in_flight.standing_sock, 0xe920, 0xe921).await?;
    for (change, agent, key) in [
        (InFlightChange::OwnerLeaves, "owner-left", 0xe930),
        (
            InFlightChange::OwnerLeavesAndRejoins,
            "owner-rejoined",
            0xe950,
        ),
        (
            InFlightChange::AllowanceWithdrawnAndRestored,
            "allowance-cycled",
            0xe970,
        ),
    ] {
        let sessions_before = session_count(fixture).await?;
        let attempt = in_flight
            .create_through(fixture, agent, key, change, ChangeLands::BeforeRegistration)
            .await?;
        expect_answer_mirrors_registration(&mut in_flight, &attempt).await?;
        let refused = attempt.registered;
        let expected = match change {
            InFlightChange::AllowanceWithdrawnAndRestored => {
                RegisterSessionRefusal::WorkspaceNotAllowed {}
            }
            InFlightChange::None
            | InFlightChange::OwnerLeaves
            | InFlightChange::OwnerLeavesAndRejoins
            | InFlightChange::PersonLinkExpired
            | InFlightChange::PersonFloorRaised => RegisterSessionRefusal::CreatorNotAllowed {},
        };
        assert_eq!(
            refused,
            RegisterFleetSessionReply::Refused { reason: expected },
            "{change:?} in flight must refuse the registration"
        );
        assert_eq!(session_count(fixture).await?, sessions_before, "{change:?}");
        if matches!(change, InFlightChange::OwnerLeaves) {
            // An Owner who is not an active member is refused at intake.
            expect_not_permitted(fixture, in_flight.owner_sock, 0xe940).await?;
            join_as_owner(
                in_flight.standing_sock,
                &org,
                fixture.workspace_id()?,
                0xe942,
                0xe943,
            )
            .await?;
        }
    }

    // 4. Changes after registration keep the session and disclose nothing.
    for (change, agent, key) in [
        (InFlightChange::OwnerLeaves, "owner-left-late", 0xea10),
        (
            InFlightChange::OwnerLeavesAndRejoins,
            "owner-rejoined-late",
            0xea30,
        ),
    ] {
        let attempt = in_flight
            .create_through(fixture, agent, key, change, ChangeLands::AfterRegistration)
            .await?;
        let central_session_id = expect_registered(&attempt, change)?;
        let answered =
            receive_person_result(in_flight.owner_sock, &attempt.correlation, "late reply").await?;
        assert_eq!(
            answered,
            TypedCallResult::Refused {
                reason: LinkCallRefusal::NotPermitted,
            },
            "{change:?} after registration must not disclose the session"
        );
        expect_person_session(fixture, &central_session_id).await?;
        if matches!(change, InFlightChange::OwnerLeaves) {
            join_as_owner(
                in_flight.standing_sock,
                &org,
                fixture.workspace_id()?,
                key + 8,
                key + 9,
            )
            .await?;
        }
    }
    // The Owner's Person link expiring after registration: the handoff finds
    // the link no longer current and reconnects it with no reply. This leaves
    // the Owner's links expired, so it runs last.
    let attempt = in_flight
        .create_through(
            fixture,
            "owner-link-expired",
            0xea50,
            InFlightChange::PersonLinkExpired,
            ChangeLands::AfterRegistration,
        )
        .await?;
    let central_session_id = expect_registered(&attempt, InFlightChange::PersonLinkExpired)?;
    let closed = read_fixture_frame(in_flight.owner_sock, "expired owner link close").await?;
    if !matches!(
        &closed,
        Some(Ok(Message::Close { code, .. }))
            if u16::from(*code) == PersonLinkCloseCode::Reconnect.code()
    ) {
        return Err(format!("expected a Reconnect close and no reply, got {closed:?}").into());
    }
    expect_person_session(fixture, &central_session_id).await?;

    // 5. The Owner's person floor rises in flight while the membership keeps
    // its generation: nothing registers. On the Person link the raised floor
    // ends the originating link, and that releases the unconsumed grant, so
    // the machine's registration finds no grant (`WrongSecret`). The
    // registration's own floor recheck, with the grant still held, is proven
    // at the dispatcher (`session_create_dispatch_test`). Fresh links replace
    // the expired ones; the raised floor ends them, so nothing is read from them.
    let owner = owner_with_machine_management_2fa(&org, fixture.now_seconds())?;
    let mut owner_sock = fixture.connect_person(&owner, link_seconds, 600).await?;
    let mut standing_sock = fixture.connect_person(&owner, link_seconds, 600).await?;
    let mut in_flight = InFlight {
        owner_sock: &mut owner_sock,
        standing_sock: &mut standing_sock,
        machine: &mut machine,
    };
    let membership_before = owner_membership(fixture).await?;
    let sessions_before = session_count(fixture).await?;
    let attempt = in_flight
        .create_through(
            fixture,
            "owner-floor-raised",
            0xea70,
            InFlightChange::PersonFloorRaised,
            ChangeLands::BeforeRegistration,
        )
        .await?;
    assert_eq!(
        attempt.registered,
        RegisterFleetSessionReply::WrongSecret {},
        "a raised floor at an unchanged membership must leave no grant to register under"
    );
    assert_eq!(owner_membership(fixture).await?, membership_before);
    assert_eq!(session_count(fixture).await?, sessions_before);
    Ok(())
}

/// The Owner's membership row in the fixture workspace: state and generation.
async fn owner_membership(fixture: &impl PortableSessionFixture) -> Result<Vec<Vec<SqlValue>>> {
    Ok(fixture
        .read(Statement {
            sql: "SELECT state, membership_generation FROM workspace_members \
                  WHERE workspace_id = ?1 AND person_id = ?2",
            args: vec![text(fixture.workspace_id()?.as_str()), text(OWNER)],
        })
        .await?
        .rows)
}

/// One Owner create carried through the machine.
struct CreateAttempt {
    correlation: CorrelationId,
    registered: RegisterFleetSessionReply,
}

/// The sockets an in-flight create moves between.
struct InFlight<'sockets> {
    owner_sock: &'sockets mut WebSocket,
    standing_sock: &'sockets mut WebSocket,
    machine: &'sockets mut WebSocket,
}

impl InFlight<'_> {
    /// Sends the Owner's create, lets `change` land before or after the
    /// machine registers with the grant, and answers the machine call. The
    /// Owner's reply is left on the socket for the caller.
    async fn create_through(
        &mut self,
        fixture: &impl PortableSessionFixture,
        agent: &str,
        key: u32,
        change: InFlightChange,
        lands: ChangeLands,
    ) -> Result<CreateAttempt> {
        let org = fixture.organization_id()?;
        let ws = fixture.workspace_id()?;
        let correlation =
            send_person_call(self.owner_sock, create_request(fixture, key)?, key + 1).await?;
        let (mac_correlation, execute) = receive_create_call(self.machine).await?;
        // DA-R5: the machine is told the verified Person, not "the Owner".
        if execute.body.creator
            != (RemoteCreateCreator::Person {
                person_id: OWNER.parse()?,
            })
        {
            return Err(format!("unexpected creator {:?}", execute.body.creator).into());
        }
        if matches!(lands, ChangeLands::BeforeRegistration) {
            self.apply(fixture, change, key).await?;
        }
        let registered = call_central::<RegisterFleetSessionRpc>(
            self.machine,
            org.clone(),
            RegisterFleetSession {
                agent_session_id: agent.parse()?,
                workspace_id: Some(ws),
                agent_program: execute.body.agent_program.clone(),
                session_kind: SessionKind::Ordinary {},
                creator: SessionCreator::CentralGrant {
                    execution: fleet_identity_protocol::SessionStartExecution::new(
                        execute.body.operation_id.clone(),
                        execute.body.mode.clone(),
                        execute.body.access,
                    )?,
                    grant: execute.body.grant.clone(),
                },
                mode: RegisterMode::Initial {},
                title: None,
                working_folder: None,
                summary: None,
            },
            key + 6,
        )
        .await?;
        let TypedCallResult::Answered { reply } = registered else {
            return Err(format!("expected an answered registration, got {registered:?}").into());
        };
        let register_reply = RegisterFleetSessionRpc::take_reply(reply)
            .ok_or("unexpected registration reply variant")?
            .body;
        if matches!(lands, ChangeLands::AfterRegistration) {
            self.apply(fixture, change, key).await?;
        }
        let machine_reply = match &register_reply {
            RegisterFleetSessionReply::Registered {
                central_session_id,
                address,
                ..
            } => ExecuteCreateSessionReply::Created {
                session: address.clone(),
                central_session_id: central_session_id.clone(),
                provider_endpoint: RemoteProviderEndpoint {
                    service_id: uuid_key(0xe9ff),
                    endpoint_id: "claude-local".to_owned(),
                },
            },
            other => ExecuteCreateSessionReply::Refused {
                reason: CreateRemoteSessionRefusal::execution_failed(format!("{other:?}")),
            },
        };
        answer_create_call(self.machine, mac_correlation, execute.target, machine_reply).await?;
        Ok(CreateAttempt {
            correlation,
            registered: register_reply,
        })
    }

    async fn apply(
        &mut self,
        fixture: &impl PortableSessionFixture,
        change: InFlightChange,
        key: u32,
    ) -> Result<()> {
        let org = fixture.organization_id()?;
        let ws = fixture.workspace_id()?;
        match change {
            InFlightChange::None => {}
            InFlightChange::OwnerLeaves => {
                leave_workspace(self.standing_sock, &org, ws, key + 2, key + 3).await?;
            }
            InFlightChange::OwnerLeavesAndRejoins => {
                leave_workspace(self.standing_sock, &org, ws.clone(), key + 2, key + 3).await?;
                join_as_owner(self.standing_sock, &org, ws, key + 4, key + 5).await?;
            }
            InFlightChange::AllowanceWithdrawnAndRestored => {
                for (state, op) in [
                    (MachineAllowanceState::Withdrawn, key + 2),
                    (MachineAllowanceState::Active, key + 4),
                ] {
                    call_person_set_allowance(
                        self.standing_sock,
                        &org,
                        fixture.machine_a()?.machine_id,
                        ws.clone(),
                        state,
                        op,
                        op + 1,
                    )
                    .await?;
                }
            }
            InFlightChange::PersonLinkExpired => {
                fixture.advance(OWNER_LINK_SECONDS + 1).await?;
            }
            InFlightChange::PersonFloorRaised => {
                let owner = Person::owner(org.as_str(), fixture.now_seconds())?;
                fixture
                    .publish_floors(
                        owner.organization_revision,
                        OWNER,
                        owner.revision + 1,
                        "active",
                    )
                    .await?;
            }
        }
        Ok(())
    }
}

/// Before the handoff check, the Owner's answer follows the registration:
/// a registered session is disclosed, a refused one is refused.
async fn expect_answer_mirrors_registration(
    in_flight: &mut InFlight<'_>,
    attempt: &CreateAttempt,
) -> Result<()> {
    let answered = receive_person_result(
        in_flight.owner_sock,
        &attempt.correlation,
        "owner create reply",
    )
    .await?;
    let TypedCallResult::Answered { reply } = answered else {
        return Err(format!("expected the Owner's create to be answered, got {answered:?}").into());
    };
    let body = CreateSessionRpc::take_reply(reply)
        .ok_or("unexpected create reply variant")?
        .body;
    let registered = matches!(
        attempt.registered,
        RegisterFleetSessionReply::Registered { .. }
    );
    if registered != matches!(body, CreateRemoteSessionReply::Created { .. }) {
        return Err(format!(
            "create answered {body:?} for registration {:?}",
            attempt.registered
        )
        .into());
    }
    Ok(())
}

fn expect_registered(
    attempt: &CreateAttempt,
    change: InFlightChange,
) -> Result<workspace_ids::CentralSessionId> {
    match &attempt.registered {
        RegisterFleetSessionReply::Registered {
            central_session_id, ..
        } => Ok(central_session_id.clone()),
        other => Err(format!("{change:?} after registration: registration was {other:?}").into()),
    }
}

/// The session is committed and recorded as created by the Owner.
async fn expect_person_session(
    fixture: &impl PortableSessionFixture,
    central_session_id: &workspace_ids::CentralSessionId,
) -> Result<()> {
    assert_eq!(
        fixture
            .read(Statement {
                sql: "SELECT creator_kind, creator_actor_id, created_by_person_id \
                      FROM actor_machine_sessions WHERE central_session_id = ?1",
                args: vec![text(central_session_id.as_str())],
            })
            .await?
            .rows,
        vec![vec![text("person"), SqlValue::Null, text(OWNER)]]
    );
    Ok(())
}

fn create_request(
    fixture: &impl PortableSessionFixture,
    key: u32,
) -> Result<central_link_protocol::CentralCall> {
    Ok(CreateSessionRpc::request(Envelope {
        target: fixture.organization_id()?,
        body: CreateRemoteSessionRequest {
            operation_id: uuid_key(key),
            target_machine_id: fixture.machine_a()?.machine_id,
            workspace_id: Some(fixture.workspace_id()?),
            agent_program: HarnessKind::Claude,
            working_directory: "/tmp/person-create-fencing".to_owned(),
            access: RemoteSessionAccess::WorkspaceWrite,
            mode: "acceptEdits".to_owned(),
            model: None,
            effort: None,
            fast: None,
            work_roots: Vec::new(),
            caller_session: None,
            delegate: false,
        },
    }))
}

/// A create in the fixture workspace on its allowed machine is refused before
/// the machine is asked.
async fn expect_not_permitted(
    fixture: &impl PortableSessionFixture,
    socket: &mut WebSocket,
    key: u32,
) -> Result<()> {
    let correlation = send_person_call(socket, create_request(fixture, key)?, key + 1).await?;
    let result = receive_person_result(socket, &correlation, "refused create reply").await?;
    if result
        != (TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted,
        })
    {
        return Err(format!("expected NotPermitted, got {result:?}").into());
    }
    Ok(())
}

async fn receive_create_call(
    machine: &mut WebSocket,
) -> Result<(
    CorrelationId,
    Envelope<CreateSessionTarget, ExecuteCreateSession>,
)> {
    let frame = receive_frame(machine).await?;
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = frame
    else {
        return Err(format!("expected the create to reach the machine, got {frame:?}").into());
    };
    let MacCall::CreateSession(envelope) = *request else {
        return Err(format!("expected CallMac::CreateSession, got {request:?}").into());
    };
    Ok((correlation_id, envelope))
}

async fn answer_create_call(
    machine: &mut WebSocket,
    correlation_id: CorrelationId,
    target: CreateSessionTarget,
    body: ExecuteCreateSessionReply,
) -> Result<()> {
    send_machine_frame(
        machine,
        LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id,
            result: Box::new(TypedCallResult::Answered {
                reply: ExecuteCreateSessionRpc::reply(Envelope { target, body }),
            }),
        }),
    )
    .await
}

async fn session_count(fixture: &impl PortableSessionFixture) -> Result<Vec<Vec<SqlValue>>> {
    Ok(fixture
        .read(Statement {
            sql: "SELECT count(*) FROM actor_machine_sessions",
            args: Vec::new(),
        })
        .await?
        .rows)
}
