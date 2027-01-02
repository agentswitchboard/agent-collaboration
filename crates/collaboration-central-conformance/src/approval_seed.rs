//! Seeds approval scenarios with requests a live provider session raises.
//!
//! Every Central approval request is raised by a provider session bound on the holder's
//! machine (`initiative/D120`), so a scenario first binds one session and then raises its
//! asks. The request ids keep the scenario's ordinal so ordering assertions stay readable.
use crate::{
    ConformanceResult as Result,
    session_link_scenarios::{SESSION_WORKSPACE, answer, call},
};
use approval_request_protocol::{
    Answer, ApprovalOffer, DecidedBy, Ending, Label, OfferedOption, OfferedOptionId,
    OfferedOptions, OptionEffect, OptionLifetime, ProviderAnswer, ProviderHolder, Raise, Title,
};
use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use fleet_identity_protocol::{
    OrganizationId, PresentedSessionSecret, RegisterFleetSession, RegisterFleetSessionReply,
    RegisterMode, SessionCreator, SessionKind, SessionSecret,
};
use reqwest_websocket::WebSocket;
use workspace_ids::{CentralSessionId, PersonId, RouterRunId};

/// The agent-session ordinal of the one provider session a seeded scenario raises from.
const SEEDED_PROVIDER: u16 = 900;

/// Registers a session on the socket's machine in [`SESSION_WORKSPACE`]: an
/// ordinary one, or a delegate asked for by `parent` with its secret.
pub async fn create_bound(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    ordinal: u16,
    parent: Option<(&CentralSessionId, SessionSecret)>,
) -> Result<(CentralSessionId, SessionSecret)> {
    let (creator, session_kind, workspace_id) = match parent {
        Some((session_id, secret)) => (
            SessionCreator::Session {
                session_id: session_id.clone(),
                presented: PresentedSessionSecret::Secret { secret },
            },
            SessionKind::Delegate {
                parent: session_id.clone(),
            },
            None,
        ),
        None => (
            SessionCreator::RouterOperator {},
            SessionKind::Ordinary {},
            Some(SESSION_WORKSPACE.parse()?),
        ),
    };
    let agent_session_id = format!("approval-provider-{ordinal}");
    let registered = call::<RegisterFleetSessionRpc>(
        socket,
        organization,
        RegisterFleetSession {
            agent_session_id: agent_session_id.parse()?,
            workspace_id,
            agent_program: fleet_identity_protocol::HarnessKind::Codex,
            session_kind,
            creator,
            mode: RegisterMode::Initial {},
            title: None,
            working_folder: None,
            summary: None,
        },
    )
    .await?;
    match answer::<RegisterFleetSessionRpc>(registered, organization)? {
        RegisterFleetSessionReply::Registered {
            central_session_id,
            address,
            secret,
        } if address.session_id.as_str() == agent_session_id => Ok((central_session_id, secret)),
        other => Err(format!("provider's Central session was not registered: {other:?}").into()),
    }
}

/// Binds the provider session whose asks a seeded scenario raises.
pub async fn bound_provider(
    socket: &mut WebSocket,
    organization: &OrganizationId,
) -> Result<CentralSessionId> {
    let (session, _) = create_bound(socket, organization, SEEDED_PROVIDER, None).await?;
    Ok(session)
}

/// A one-option provider approval `session` raises on `run`, with the ordinal's request id.
pub fn provider_ask(run: &RouterRunId, session: &CentralSessionId, ordinal: u16) -> Result<Raise> {
    Ok(Raise::ProviderApproval {
        request_id: format!("019f0000-0000-7000-8000-{ordinal:012x}").parse()?,
        holder: ProviderHolder {
            session_id: session.clone(),
            router_run: run.clone(),
        },
        offer: ApprovalOffer::new(
            Title::new("Approve the seeded provider request")?,
            None,
            None,
            OfferedOptions::new(vec![OfferedOption {
                id: seeded_option()?,
                label: Label::new("Allow")?,
                effect: OptionEffect::Allow,
                lasts: OptionLifetime::ThisRequest {},
            }])?,
        )?,
    })
}

/// The only option a seeded ask offers.
pub fn seeded_option() -> Result<OfferedOptionId> {
    Ok(OfferedOptionId::new(1)?)
}

/// The answer that chooses the seeded ask's option.
pub fn seeded_allow() -> Result<Answer> {
    Ok(Answer::Approval {
        option_id: seeded_option()?,
    })
}

/// The ending a seeded ask reaches when `person` chooses its option.
pub fn seeded_decided(person: PersonId) -> Result<Ending> {
    Ok(Ending::Decided {
        answer: ProviderAnswer::Approval {
            option_id: seeded_option()?,
        },
        by: DecidedBy::Person { person_id: person },
    })
}
