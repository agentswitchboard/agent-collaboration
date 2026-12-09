//! The ticket authority sessions open on one native socket (`sessions/DEL-23`, plan §3).
//!
//! Subscribe before snapshot: the socket takes its organization's wake receiver before the
//! session reads anything, so a commit at any point after that marks the receiver changed.
//! After `Ready` the socket advances every session once, then on every change. Sessions read
//! the durable log after their own cursor, so a wake that arrives late or twice changes nothing.

use super::Runtime;
use crate::workspace_ticket_custody::TicketFeedWakes;
use central_link_protocol::ticket_authority_feed::{
    TicketAuthorityFeedFrame, TicketAuthorityRefusal, TicketAuthorityRefused,
};
use central_link_protocol::{DataFrame, LinkFrame};
use collaboration_central_core::ticket_authority_feed::{
    SessionOpenFailure, TicketAuthorityScope, TicketAuthoritySyncSession,
};
use fleet_identity_protocol::OrganizationId;
use tokio::sync::watch;
use workspace_ids::TicketAuthoritySyncId;

/// Most sessions one socket holds: a daemon reads a handful of machines at once.
const MAX_SESSIONS_PER_SOCKET: usize = 16;

pub(super) struct SocketTicketFeeds {
    wake: Option<watch::Receiver<u64>>,
    sessions: Vec<TicketAuthoritySyncSession>,
}

fn link(frame: TicketAuthorityFeedFrame) -> LinkFrame {
    LinkFrame::Data(frame.into())
}

/// Writes feed frames in order; a failed write ends the socket and with it every session.
pub(super) async fn send_all(
    socket: &mut axum::extract::ws::WebSocket,
    writes: &super::link_io::LinkWrites<'_>,
    frames: Vec<LinkFrame>,
) -> bool {
    for frame in frames {
        if !writes.send(socket, &frame).await {
            return false;
        }
    }
    true
}

fn refused(sync_id: TicketAuthoritySyncId, reason: TicketAuthorityRefusal) -> Vec<LinkFrame> {
    vec![LinkFrame::Data(DataFrame::TicketAuthorityRefused(
        TicketAuthorityRefused { sync_id, reason },
    ))]
}

impl SocketTicketFeeds {
    pub(super) const fn new() -> Self {
        Self {
            wake: None,
            sessions: Vec::new(),
        }
    }

    /// A Router subscribes on its machine link for its own machine only.
    pub(super) async fn subscribe_machine(
        &mut self,
        wakes: &TicketFeedWakes,
        runtime: &Runtime,
        connection: &collaboration_central_core::ValidatedMachineConnection,
        subscribe: central_link_protocol::ticket_authority_feed::SubscribeTicketAuthority,
    ) -> Vec<LinkFrame> {
        if &subscribe.target_machine_id != connection.machine_id() {
            return refused(subscribe.sync_id, TicketAuthorityRefusal::NotPermitted {});
        }
        let scope = TicketAuthorityScope::Machine {
            machine: subscribe.target_machine_id,
        };
        self.open(
            wakes,
            runtime,
            connection.organization_id(),
            subscribe.sync_id,
            scope,
        )
        .await
    }

    /// Registers the wake, opens the session, and returns its frames through `Ready` followed
    /// by anything committed while it opened.
    pub(super) async fn open(
        &mut self,
        wakes: &TicketFeedWakes,
        runtime: &Runtime,
        organization: &OrganizationId,
        sync_id: TicketAuthoritySyncId,
        scope: TicketAuthorityScope,
    ) -> Vec<LinkFrame> {
        if self.sessions.len() >= MAX_SESSIONS_PER_SOCKET
            || self
                .sessions
                .iter()
                .any(|session| session.sync_id() == &sync_id)
        {
            return refused(sync_id, TicketAuthorityRefusal::NotPermitted {});
        }
        // A fresh receiver has seen the current value; a kept one keeps any change still
        // pending for the sessions already open.
        let wake = self
            .wake
            .take()
            .unwrap_or_else(|| wakes.subscribe(organization));
        let opened = runtime
            .open_ticket_authority_session(sync_id.clone(), scope)
            .await;
        self.wake = Some(wake);
        match opened {
            Ok((session, frames)) => {
                self.sessions.push(session);
                frames.into_iter().map(link).collect()
            }
            Err(SessionOpenFailure::Refused(reason)) => refused(sync_id, reason),
            Err(SessionOpenFailure::Store(_)) => {
                refused(sync_id, TicketAuthorityRefusal::Unavailable {})
            }
        }
    }

    /// Resolves when the organization's feed may have advanced; never while no session is open.
    pub(super) async fn changed(&mut self) {
        match (&mut self.wake, self.sessions.is_empty()) {
            (Some(wake), false) => {
                if wake.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
            _ => std::future::pending::<()>().await,
        }
    }

    /// The pushes for every open session. `None` ends the socket: a session that cannot read
    /// its feed must not stay open, and the subscriber resyncs on a new link.
    pub(super) async fn advance(&mut self, runtime: &Runtime) -> Option<Vec<LinkFrame>> {
        let mut frames = Vec::new();
        for session in &mut self.sessions {
            let pushes = runtime
                .advance_ticket_authority_session(session)
                .await
                .ok()?;
            frames.extend(pushes.into_iter().map(link));
        }
        Some(frames)
    }
}
