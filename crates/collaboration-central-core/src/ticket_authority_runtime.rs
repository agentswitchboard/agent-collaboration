//! The runtime's entry points for workspace-capability tickets (`sessions/DEL-23`, R58). They
//! live apart from `ticket_authority_feed` so the feed never names the runtime; this module
//! holds no types of its own.

use crate::WorkspaceRuntime;
use crate::ticket_authority_feed::{
    DecidedTicket, SessionOpenFailure, TicketAuthorityScope, TicketAuthoritySyncSession,
    TicketCustodyPort,
};
use central_link_protocol::person_link_rpc::IssueMachineCapabilityTicket;
use central_link_protocol::ticket_authority_feed::{
    TicketAuthorityFeedFrame, TicketAuthorityRefusal,
};
use central_person_link::PersonSocketAttachment;
use central_storage::StoreFailure;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use std::sync::Arc;
use workspace_ids::TicketAuthoritySyncId;

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// The host's ticket signing-key custody. Without it no ticket is issued and no feed opens.
    #[must_use]
    pub fn with_ticket_custody(mut self, custody: Arc<dyn TicketCustodyPort>) -> Self {
        self.ticket_custody = Some(custody);
        self
    }

    /// Called after every commit that may have appended to the revocation feed, so the host
    /// wakes its open sessions. A wake carries nothing: sessions read the durable log.
    #[must_use]
    pub fn with_revocation_feed_observer(mut self, observer: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.revocation_feed_advanced = observer;
        self
    }

    /// Wakes the host's open sessions after a commit made outside a person or machine call,
    /// such as a ticket signing-key lifecycle step.
    pub fn notify_revocation_feed(&self) {
        (self.revocation_feed_advanced)();
    }

    /// Opens one sync session. The host has already registered the subscriber's wake.
    ///
    /// # Errors
    ///
    /// See [`SessionOpenFailure`].
    pub async fn open_ticket_authority_session(
        &self,
        sync_id: TicketAuthoritySyncId,
        scope: TicketAuthorityScope,
    ) -> Result<(TicketAuthoritySyncSession, Vec<TicketAuthorityFeedFrame>), SessionOpenFailure>
    {
        let custody = self
            .ticket_custody
            .as_deref()
            .ok_or(SessionOpenFailure::Refused(
                TicketAuthorityRefusal::Unavailable {},
            ))?;
        TicketAuthoritySyncSession::open(
            self.execution.statement_host(),
            custody,
            self.execution.organization().as_str(),
            sync_id,
            scope,
        )
        .await
    }

    /// The pushes for every relevant change committed since the session last advanced.
    ///
    /// # Errors
    ///
    /// A store failure; the host ends the session.
    pub async fn advance_ticket_authority_session(
        &self,
        session: &mut TicketAuthoritySyncSession,
    ) -> Result<Vec<TicketAuthorityFeedFrame>, StoreFailure> {
        session
            .advance(
                self.execution.statement_host(),
                self.execution.organization().as_str(),
            )
            .await
    }

    /// Decides one ticket for the person on `connection`; the caller holds the organization turn
    /// and has checked the connection is still current.
    pub(crate) async fn decide_ticket_on_person_link(
        &self,
        connection: &PersonSocketAttachment,
        request: &IssueMachineCapabilityTicket,
    ) -> Result<DecidedTicket, StoreFailure> {
        let now_ms = u64::try_from(self.execution.clock().now().unix_millis())
            .map_err(|_| StoreFailure::Unavailable)?;
        DecidedTicket::decide(
            self.execution.statement_host(),
            self.ticket_custody.clone(),
            self.execution.organization().as_str(),
            connection.person(),
            request,
            now_ms,
        )
        .await
    }
}
