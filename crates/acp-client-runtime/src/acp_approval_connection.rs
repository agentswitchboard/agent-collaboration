//! Adapt ACP cancellation signals and callback tasks to the shared turn lease.
use crate::{
    AcpRequestPayloads,
    approval_bridge::{AcpApprovalCustodyAttachment, ConnectionApprovalScope, NoAnswerCarriers},
};
use std::{future::Future, sync::Arc};
pub(crate) use switchboard_harness_approval_custody::ActiveApprovalContext;
use switchboard_harness_approval_custody::{
    ConnectionApprovalScopeHandle, approval_response_barrier::PermissionResponseGuard,
};
use switchboard_harness_contracts::{
    OwnerIncarnation, RequestCancellationSignal, RequestFuture, SessionGeneration, TurnId,
};

pub type OwnerApprovalBindings<P> =
    switchboard_harness_approval_custody::OwnerApprovalBindings<P, ConnectionApprovalScope>;
pub type OwnerApprovalLease<P> =
    switchboard_harness_approval_custody::OwnerApprovalLease<P, ConnectionApprovalScope>;

impl ConnectionApprovalScopeHandle for ConnectionApprovalScope {
    fn emit_session_closed(
        &self,
        session: &str,
        incarnation: Option<OwnerIncarnation>,
        generation: Option<SessionGeneration>,
    ) {
        self.emit_session_closed(session, incarnation, generation)
    }
    fn emit_connection_lost(&self) {
        self.emit_connection_lost()
    }
    fn emit_reply_handle_unavailable_for_run(
        &self,
        session: &str,
        incarnation: OwnerIncarnation,
        generation: SessionGeneration,
    ) {
        self.emit_reply_handle_unavailable_for_run(session, incarnation, generation)
    }
    fn emit_turn_stopped(
        &self,
        session: &str,
        incarnation: OwnerIncarnation,
        generation: SessionGeneration,
        turn: TurnId,
    ) {
        self.emit_turn_stopped(session, incarnation, generation, turn)
    }
}

pub(crate) trait AcpApprovalConnection {
    fn attach_approval_custody(
        &self,
        attachment: AcpApprovalCustodyAttachment,
        no_answer_carriers: NoAnswerCarriers,
    );
    fn spawn_callback(
        &self,
        connection: &agent_client_protocol::ConnectionTo<agent_client_protocol::Agent>,
        callback: impl Future<Output = Result<(), agent_client_protocol::Error>> + Send + 'static,
    ) -> Result<(), agent_client_protocol::Error>;
}

impl<P: AcpRequestPayloads> AcpApprovalConnection for OwnerApprovalBindings<P> {
    fn attach_approval_custody(
        &self,
        attachment: AcpApprovalCustodyAttachment,
        no_answer_carriers: NoAnswerCarriers,
    ) {
        self.attach_scope(attachment.for_connection(no_answer_carriers));
    }

    /// The SDK can stop polling its tasks on EOF. Keep the admitted callback
    /// alive until ACP has stopped its policy and settled the responder.
    fn spawn_callback(
        &self,
        connection: &agent_client_protocol::ConnectionTo<agent_client_protocol::Agent>,
        callback: impl Future<Output = Result<(), agent_client_protocol::Error>> + Send + 'static,
    ) -> Result<(), agent_client_protocol::Error> {
        let tracked = self.track_callback(callback);
        let retirement = self.retirement_signal();
        connection.spawn(async move {
            let result = match tracked.await {
                Ok(result) => result,
                Err(_) => Err(agent_client_protocol::Error::internal_error()),
            };
            result.inspect_err(|_| retirement.cancel())
        })
    }
}

pub(crate) struct AcpPeerCancellation(pub agent_client_protocol::RequestCancellation);
impl RequestCancellationSignal for AcpPeerCancellation {
    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
    fn cancelled(&self) -> RequestFuture<'_, ()> {
        Box::pin(self.0.cancelled())
    }
}

pub(crate) trait AcpResponseTracking {
    fn track_response(
        &self,
        method: &'static str,
        id: &impl serde::Serialize,
        peer: agent_client_protocol::RequestCancellation,
    ) -> Option<PermissionResponseGuard>;
}
impl<P: AcpRequestPayloads> AcpResponseTracking for ActiveApprovalContext<P> {
    fn track_response(
        &self,
        method: &'static str,
        id: &impl serde::Serialize,
        peer: agent_client_protocol::RequestCancellation,
    ) -> Option<PermissionResponseGuard> {
        self.track_peer_response(
            method,
            serde_json::to_string(id).unwrap_or_default(),
            Arc::new(AcpPeerCancellation(peer)),
        )
    }
}
