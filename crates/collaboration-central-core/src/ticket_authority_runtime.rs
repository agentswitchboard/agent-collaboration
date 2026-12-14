//! The runtime's entry points for workspace-capability tickets (`sessions/DEL-23`, R58). They
//! live apart from `ticket_authority_feed` so the feed never names the runtime; this module
//! holds no types of its own.

use crate::WorkspaceRuntime;
use crate::ticket_authority_feed::{
    DecidedTicket, PersistedTicketFeedCursor, SessionOpenFailure, TicketAuthorityScope,
    TicketAuthoritySyncSession, TicketCustodyPort,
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
        self.wake_revocation_feed();
    }

    /// The one post-commit wake of the host's open sessions.
    pub(crate) fn wake_revocation_feed(&self) {
        #[cfg(feature = "test-support")]
        {
            let mut hold = self
                .revocation_feed_wake_hold
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if hold.0 {
                hold.1 = true;
                return;
            }
        }
        (self.revocation_feed_advanced)();
    }

    /// Holds every post-commit wake until [`Self::release_revocation_feed_wakes`], as a delayed
    /// notification would; commits still land in the durable log.
    #[cfg(feature = "test-support")]
    pub fn hold_revocation_feed_wakes(&self) {
        self.revocation_feed_wake_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0 = true;
    }

    /// Ends the hold and delivers one wake if any arrived while held.
    #[cfg(feature = "test-support")]
    pub fn release_revocation_feed_wakes(&self) {
        let pending = {
            let mut hold = self
                .revocation_feed_wake_hold
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let pending = hold.1;
            *hold = (false, false);
            pending
        };
        if pending {
            (self.revocation_feed_advanced)();
        }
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
        let host = self.execution.statement_host();
        let organization = self.execution.organization().as_str();
        let opening =
            TicketAuthoritySyncSession::read_snapshot(host, custody, organization, sync_id, scope)
                .await?;
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::AfterTicketFeedSnapshot)
            .await;
        opening.catch_up(host, organization).await
    }

    /// Restores a hibernating subscriber without opening a new sync epoch.
    ///
    /// # Errors
    ///
    /// A corrupt cursor or unreadable store requires a fresh connection.
    pub async fn rehydrate_ticket_authority_session(
        &self,
        persisted: PersistedTicketFeedCursor,
    ) -> Result<TicketAuthoritySyncSession, StoreFailure> {
        TicketAuthoritySyncSession::rehydrate(self.execution.statement_host(), persisted).await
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
