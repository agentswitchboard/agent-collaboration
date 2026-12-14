//! Central's side of workspace-capability tickets (`sessions/DEL-23`, R58): issuing a ticket to a
//! signed-in person, and serving the ticket authority feed to the Router of each machine and to
//! each person's daemon. The runtime's entry points live in `ticket_authority_runtime`, so this
//! module never names the runtime.

mod authority_reads;
mod custody_port;
mod feed_scope;
mod sync_session;
mod ticket_issuance;

pub use custody_port::TicketCustodyPort;
pub use feed_scope::{
    MAX_MACHINE_SESSIONS_PER_SOCKET, MAX_PERSON_SESSIONS_PER_SOCKET, TicketAuthorityScope,
};
pub use sync_session::{
    OpeningTicketAuthoritySession, PersistedTicketFeedCursor, SessionOpenFailure,
    TicketAuthoritySyncSession,
};

use central_link_protocol::person_link_rpc::{
    IssueMachineCapabilityTicket, IssueMachineCapabilityTicketRefusal,
    IssueMachineCapabilityTicketResult,
};
use central_storage::StoreFailure;
use fleet_runtime_ports::CentralStore;
use std::sync::Arc;
use workspace_ids::PersonId;

/// A decided ticket: either already answered, or claims to sign after the turn is released.
pub(crate) struct DecidedTicket(DecidedTicketState);

enum DecidedTicketState {
    Answered(IssueMachineCapabilityTicketResult),
    Sign {
        custody: Arc<dyn TicketCustodyPort>,
        claims: crate::ticket_key_custody::TicketIssuanceClaims,
        workspaces: Vec<workspace_ids::WorkspaceId>,
    },
}

impl DecidedTicket {
    /// Decides one ticket for `person` from the store as it is now; the caller holds the
    /// organization turn. Without custody the answer is `IssuanceUnavailable`.
    pub(crate) async fn decide(
        host: &impl CentralStore,
        custody: Option<Arc<dyn TicketCustodyPort>>,
        organization: &str,
        person: &PersonId,
        request: &IssueMachineCapabilityTicket,
        now_ms: u64,
    ) -> Result<Self, StoreFailure> {
        let Some(custody) = custody else {
            return Ok(Self(DecidedTicketState::Answered(
                IssueMachineCapabilityTicketResult::Refused {
                    reason: IssueMachineCapabilityTicketRefusal::IssuanceUnavailable {},
                },
            )));
        };
        Ok(Self(
            match ticket_issuance::decide_ticket_scope(host, organization, person, request, now_ms)
                .await?
            {
                ticket_issuance::TicketScope::Refused(reason) => {
                    DecidedTicketState::Answered(IssueMachineCapabilityTicketResult::Refused {
                        reason,
                    })
                }
                ticket_issuance::TicketScope::Claims(claims, workspaces) => {
                    DecidedTicketState::Sign {
                        custody,
                        claims,
                        workspaces,
                    }
                }
            },
        ))
    }

    /// Signs and releases the ticket through the guarded issuance, outside the turn.
    pub(crate) async fn issue(self) -> IssueMachineCapabilityTicketResult {
        match self.0 {
            DecidedTicketState::Answered(answer) => answer,
            DecidedTicketState::Sign {
                custody,
                claims,
                workspaces,
            } => ticket_issuance::issue_decided_ticket(custody.as_ref(), claims, workspaces).await,
        }
    }
}
