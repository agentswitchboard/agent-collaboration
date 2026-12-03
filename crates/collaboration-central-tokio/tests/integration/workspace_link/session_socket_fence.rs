//! Physical replacement must order session mutations independently of enrollment.

use super::{Fixture, INSTALLATION, connect, receive, signed_clock};
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, LinkFrame, TypedCallResult,
    session_lifecycle_rpc::{EndFleetSessionRpc, RegisterFleetSessionRpc},
};
use central_storage::SqlValue;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    fixture_link_reader::read_fixture_frame,
    session_link_scenarios::{
        register, session_identity_records, session_mutation_records, session_records,
    },
};
use collaboration_central_tokio::test_support::start_session_link_fixture;
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, EndedSessionCause, OrganizationId,
    RegisterFleetSessionReply, RouterEndCause, SessionSettlement,
};
use fleet_rpc::Envelope;
use fleet_runtime::PausePoint;
use reqwest_websocket::{Message, WebSocket};

use super::super::fixture::send;

const OLD_REGISTER: &str = "019f0000-0000-7000-8000-00000000ce40";
const REPLACEMENT_END: &str = "019f0000-0000-7000-8000-00000000ce41";
const CONTROL_REGISTER: &str = "019f0000-0000-7000-8000-00000000ce42";
const DELAYED_SESSION: &str = "delayed-register-on-retired-socket";
const COMMITTED_SESSION: &str = "register-committed-with-answer-discarded";
const CONTROL_SESSION: &str = "register-on-replacement-socket";

#[tokio::test]
async fn replacement_end_of_unseen_address_fences_the_paused_register() -> Result<()> {
    let mut fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        let control = delay_register_through_replacement_end(&fixture).await?;

        // Reopen Central's actual SQLite stores once the retired handler has left.
        fixture.restart_host().await?;
        let reopened = fixture.host.central(&fixture.organization_id).await?;
        let rows = reopened
            .runtime()
            .statement_host()
            .read(session_records())
            .await?
            .rows;
        if rows != vec![session_row(control.as_str(), "active", CONTROL_SESSION)] {
            return Err(format!(
                "only the replacement control should survive reopen, got {rows:?}"
            )
            .into());
        }
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

async fn delay_register_through_replacement_end(
    fixture: &Fixture,
) -> Result<workspace_ids::CentralSessionId> {
    let organization = &fixture.organization_id;
    let mut old_socket = connect(fixture).await?;
    let owner = fixture.host.central(organization).await?;
    let store = owner.runtime().statement_host();
    let identities = store.read(session_identity_records()).await?.rows;
    let mut before_session_transaction = owner
        .runtime()
        .pause_points()
        .hold_central(PausePoint::BeforeSessionTransaction);
    send_call::<RegisterFleetSessionRpc>(
        &mut old_socket,
        organization,
        OLD_REGISTER,
        register(DELAYED_SESSION)?,
    )
    .await?;
    tokio::select! {
        () = before_session_transaction.until_held() => {},
        early = read_fixture_frame(&mut old_socket, "old Register before the barrier") => {
            let _ = early?;
            return Err("old Register left the socket before reaching BeforeSessionTransaction".into());
        }
    }

    // An observed Welcome comes after physical replacement under the organization turn.
    // Both sockets use the fixture's one bearer and therefore the same enrollment.
    let mut replacement = connect(fixture).await?;
    if end_address(&mut replacement, organization, DELAYED_SESSION).await?
        != (EndFleetSessionReply::NoSuchSession {})
    {
        return Err("replacement End must see no session while the old Register is held".into());
    }
    if !store
        .read(session_mutation_records())
        .await?
        .rows
        .is_empty()
        || store.read(session_identity_records()).await?.rows != identities
    {
        return Err("End of an unseen address wrote a session or identity row".into());
    }

    before_session_transaction.release();
    // A retired socket suppresses writes in the transport. Its terminal frame or EOF
    // orders this readback after the released handler, including on a wrong build.
    match read_fixture_frame(&mut old_socket, "retired socket termination").await? {
        None | Some(Ok(Message::Close { .. }) | Err(_)) => {}
        Some(Ok(_)) => return Err("retired socket emitted a frame after replacement".into()),
    }
    if !store
        .read(session_mutation_records())
        .await?
        .rows
        .is_empty()
        || store.read(session_identity_records()).await?.rows != identities
    {
        return Err(
            "retired Register committed an orphan after replacement End returned NoSuchSession"
                .into(),
        );
    }

    send_call::<RegisterFleetSessionRpc>(
        &mut replacement,
        organization,
        CONTROL_REGISTER,
        register(CONTROL_SESSION)?,
    )
    .await?;
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        ..
    } = read_answer::<RegisterFleetSessionRpc>(&mut replacement, organization, CONTROL_REGISTER)
        .await?
    else {
        return Err("eligible replacement carrier could not register its control address".into());
    };
    if address.machine_id.as_str() != INSTALLATION || address.session_id.as_str() != CONTROL_SESSION
    {
        return Err("control reply did not bind the replacement carrier's physical address".into());
    }
    Ok(central_session_id)
}

#[tokio::test]
async fn replacement_end_settles_a_committed_register_whose_answer_was_discarded() -> Result<()> {
    let mut fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        let central_id = discard_register_answer_then_end(&fixture).await?;
        fixture.restart_host().await?;
        let reopened = fixture.host.central(&fixture.organization_id).await?;
        if reopened
            .runtime()
            .statement_host()
            .read(session_records())
            .await?
            .rows
            != vec![session_row(&central_id, "ended", COMMITTED_SESSION)]
        {
            return Err(
                "the committed address and replacement settlement did not survive reopen".into(),
            );
        }
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

async fn discard_register_answer_then_end(fixture: &Fixture) -> Result<String> {
    let organization = &fixture.organization_id;
    let mut old_socket = connect(fixture).await?;
    send_call::<RegisterFleetSessionRpc>(
        &mut old_socket,
        organization,
        OLD_REGISTER,
        register(COMMITTED_SESSION)?,
    )
    .await?;
    // The test's transport reader consumes the correlated answer without returning it
    // to the caller. The caller has only the agent address when it sends replacement End.
    discard_register_answer(&mut old_socket, organization).await?;
    let owner = fixture.host.central(organization).await?;
    let store = owner.runtime().statement_host();
    let rows = store.read(session_records()).await?.rows;
    let [row] = rows.as_slice() else {
        return Err("expected exactly one committed Register row".into());
    };
    let [
        SqlValue::Text(central_id),
        SqlValue::Text(state),
        SqlValue::Text(agent_id),
    ] = row.as_slice()
    else {
        return Err("unexpected durable Register row shape".into());
    };
    if state != "active" || agent_id != COMMITTED_SESSION {
        return Err(
            "Register did not commit the active session before the discarded answer".into(),
        );
    }

    let mut replacement = connect(fixture).await?;
    if !matches!(
        end_address(&mut replacement, organization, COMMITTED_SESSION).await?,
        EndFleetSessionReply::Settled {
            central_session_id,
            address,
            settlement: SessionSettlement::Ended { cause: EndedSessionCause::GivenUp {}, .. },
        } if central_session_id.as_str() == central_id
            && address.machine_id.as_str() == INSTALLATION
            && address.session_id.as_str() == COMMITTED_SESSION
    ) {
        return Err("replacement End did not settle the committed address as GivenUp".into());
    }
    Ok(central_id.clone())
}

async fn discard_register_answer(
    socket: &mut WebSocket,
    organization: &OrganizationId,
) -> Result<()> {
    if !matches!(
        read_answer::<RegisterFleetSessionRpc>(socket, organization, OLD_REGISTER).await?,
        RegisterFleetSessionReply::Registered { .. }
    ) {
        return Err("the discarded reply was not a successful Register answer".into());
    }
    Ok(())
}

async fn end_address(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    agent_session_id: &str,
) -> Result<EndFleetSessionReply> {
    send_call::<EndFleetSessionRpc>(
        socket,
        organization,
        REPLACEMENT_END,
        EndFleetSession {
            target: EndSessionTarget::Address {
                agent_session_id: agent_session_id.parse()?,
            },
            cause: RouterEndCause::GivenUp {},
        },
    )
    .await?;
    read_answer::<EndFleetSessionRpc>(socket, organization, REPLACEMENT_END).await
}

async fn send_call<R: CentralLinkRpc<Target = OrganizationId>>(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    correlation: &str,
    body: R::Request,
) -> Result<()> {
    let request = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation.parse()?,
        request: Box::new(R::request(Envelope {
            target: organization.clone(),
            body,
        })),
    });
    send(socket, &request).await
}

async fn read_answer<R: CentralLinkRpc<Target = OrganizationId>>(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    correlation: &str,
) -> Result<R::Reply> {
    let expected: CorrelationId = correlation.parse()?;
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = receive(socket).await?
    else {
        return Err("expected a typed Central session reply".into());
    };
    if correlation_id != expected {
        return Err("typed Central session reply used another call's correlation".into());
    }
    let TypedCallResult::Answered { reply } = *result else {
        return Err("Central session call was refused".into());
    };
    R::take_reply(reply)
        .filter(|envelope| &envelope.target == organization)
        .map(|envelope| envelope.body)
        .ok_or_else(|| "Central session reply used another marker or organization".into())
}

fn session_row(id: &str, state: &str, address: &str) -> Vec<SqlValue> {
    [id, state, address]
        .into_iter()
        .map(|value| SqlValue::Text(value.to_owned()))
        .collect()
}
