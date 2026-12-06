//! A signed-in Owner's `CreateSession` (`workspace-collaboration/DEL-04`, D8):
//! 1. A Person without the Owner witness, and an Owner who is not an active
//!    member, are refused `NotPermitted` before any machine is asked.
//! 2. An active member Owner's create registers a session recorded as created
//!    by that person.
//! 3. In flight, after the grant reaches the machine and before it registers:
//!    the Owner leaving, the Owner leaving and rejoining, and the machine's
//!    allowance withdrawn and allowed again each make the registration refuse,
//!    writing no session.
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, LinkCallRefusal, LinkFrame, MacCall, MacCallKind,
    MacLinkRpc, TypedCallResult,
    person_link_rpc::MachineAllowanceState,
    session_create_rpc::{
        CreateRemoteSessionRefusal, CreateRemoteSessionReply, CreateRemoteSessionRequest,
        CreateSessionRpc, CreateSessionTarget, ExecuteCreateSession, ExecuteCreateSessionReply,
        ExecuteCreateSessionRpc, RemoteProviderEndpoint, RemoteSessionAccess,
    },
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::{
    HarnessKind, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode,
    RegisterSessionRefusal, SessionCreator, SessionKind,
};
use fleet_rpc::Envelope;
use reqwest_websocket::WebSocket;

use super::{
    PortableSessionFixture, call_central, connect_ready_machine, install_owner_and_member_floors,
    member_with_fresh_2fa,
    owner_membership_fencing::add_second_manager,
    owner_witness::{join_as_owner, leave_workspace, receive_person_result, send_person_call},
    post_issuance_standing::{call_person_set_allowance, owner_with_machine_management_2fa},
    send_machine_frame, text, uuid_key,
};
use crate::{
    ConformanceResult as Result, approval_link_scenarios::receive_frame, signin_fixtures::OWNER,
};

/// What happens to the Owner's standing while the grant is in flight.
#[derive(Clone, Copy, Debug)]
enum InFlightChange {
    None,
    OwnerLeaves,
    OwnerLeavesAndRejoins,
    AllowanceWithdrawnAndRestored,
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
    let mut owner_sock = fixture.connect_person(&owner, 300, 600).await?;
    let mut standing_sock = fixture.connect_person(&owner, 300, 600).await?;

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
    let created = create_through(
        fixture,
        &mut owner_sock,
        &mut standing_sock,
        &mut machine,
        "owner-created",
        0xe910,
        InFlightChange::None,
    )
    .await?;
    let RegisterFleetSessionReply::Registered {
        central_session_id, ..
    } = created
    else {
        return Err(
            format!("expected the member Owner's create to register, got {created:?}").into(),
        );
    };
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

    // 3. In-flight changes register nothing.
    add_second_manager(fixture, &mut standing_sock, 0xe920, 0xe921).await?;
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
        let refused = create_through(
            fixture,
            &mut owner_sock,
            &mut standing_sock,
            &mut machine,
            agent,
            key,
            change,
        )
        .await?;
        let expected = match change {
            InFlightChange::AllowanceWithdrawnAndRestored => {
                RegisterSessionRefusal::WorkspaceNotAllowed {}
            }
            InFlightChange::None
            | InFlightChange::OwnerLeaves
            | InFlightChange::OwnerLeavesAndRejoins => RegisterSessionRefusal::CreatorNotAllowed {},
        };
        assert_eq!(
            refused,
            RegisterFleetSessionReply::Refused { reason: expected },
            "{change:?} in flight must refuse the registration"
        );
        assert_eq!(session_count(fixture).await?, sessions_before, "{change:?}");
        if matches!(change, InFlightChange::OwnerLeaves) {
            // An Owner who is not an active member is refused at intake.
            expect_not_permitted(fixture, &mut owner_sock, 0xe940).await?;
            join_as_owner(
                &mut standing_sock,
                &org,
                fixture.workspace_id()?,
                0xe942,
                0xe943,
            )
            .await?;
        }
    }
    Ok(())
}

/// Sends the Owner's create, lets `change` happen while the grant is at the
/// machine, registers with the grant and answers the machine call. Returns
/// the registration's reply.
async fn create_through(
    fixture: &impl PortableSessionFixture,
    owner_sock: &mut WebSocket,
    standing_sock: &mut WebSocket,
    machine: &mut WebSocket,
    agent: &str,
    key: u32,
    change: InFlightChange,
) -> Result<RegisterFleetSessionReply> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_id = fixture.machine_a()?.machine_id;
    let correlation = send_person_call(owner_sock, create_request(fixture, key)?, key + 1).await?;
    let (mac_correlation, execute) = receive_create_call(machine).await?;
    match change {
        InFlightChange::None => {}
        InFlightChange::OwnerLeaves => {
            leave_workspace(standing_sock, &org, ws.clone(), key + 2, key + 3).await?;
        }
        InFlightChange::OwnerLeavesAndRejoins => {
            leave_workspace(standing_sock, &org, ws.clone(), key + 2, key + 3).await?;
            join_as_owner(standing_sock, &org, ws.clone(), key + 4, key + 5).await?;
        }
        InFlightChange::AllowanceWithdrawnAndRestored => {
            for (state, op) in [
                (MachineAllowanceState::Withdrawn, key + 2),
                (MachineAllowanceState::Active, key + 4),
            ] {
                call_person_set_allowance(
                    standing_sock,
                    &org,
                    machine_id.clone(),
                    ws.clone(),
                    state,
                    op,
                    op + 1,
                )
                .await?;
            }
        }
    }
    let registered = call_central::<RegisterFleetSessionRpc>(
        machine,
        org.clone(),
        RegisterFleetSession {
            agent_session_id: agent.parse()?,
            workspace_id: Some(ws),
            agent_program: execute.body.agent_program.clone(),
            session_kind: SessionKind::Ordinary {},
            creator: SessionCreator::CentralGrant {
                grant: execute.body.grant.clone(),
            },
            mode: RegisterMode::Initial {},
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
    answer_create_call(machine, mac_correlation, execute.target, machine_reply).await?;
    let answered = receive_person_result(owner_sock, &correlation, "owner create reply").await?;
    let TypedCallResult::Answered { reply } = answered else {
        return Err(format!("expected the Owner's create to be answered, got {answered:?}").into());
    };
    let body = CreateSessionRpc::take_reply(reply)
        .ok_or("unexpected create reply variant")?
        .body;
    let registered_here = matches!(register_reply, RegisterFleetSessionReply::Registered { .. });
    if registered_here != matches!(body, CreateRemoteSessionReply::Created { .. }) {
        return Err(format!("create answered {body:?} for registration {register_reply:?}").into());
    }
    Ok(register_reply)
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
