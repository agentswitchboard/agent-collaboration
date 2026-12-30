//! Host-neutral Central-to-Mac transport for remote session creation (`CallMac(CreateSession)`).
//!
//! Implemented by both the native Tokio Central host (`collaboration-central-tokio`) and the
//! Cloudflare Durable Object host (`collaboration-central-cloudflare`) so authorization and
//! grant dispatch stay shared and wasm32-compatible.

use central_link_protocol::session_create_rpc::{
    CreateSessionTarget, ExecuteCreateSession, ExecuteCreateSessionReply,
};
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use std::{future::Future, pin::Pin, time::Duration};
use workspace_ids::MachineId;

/// Generous call timeout for remote session creation over `CallMac`, allowing the target Mac
/// to start a provider process and complete `RegisterFleetSession` back to Central.
pub const REMOTE_CREATE_CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Why Central could not dispatch or complete a `CallMac(CreateSession)` on the target Mac.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RemoteCreateTransportError {
    MachineOffline,
    TargetRequiresUpdate,
    MachineDoesNotHandleCreate,
    CallFailed(String),
}

pub type RemoteCreateLookupFuture<'call> = Pin<
    Box<
        dyn Future<
                Output = Result<
                    (EnrollmentId, central_link_protocol::MacVocabulary),
                    RemoteCreateTransportError,
                >,
            > + Send
            + 'call,
    >,
>;

pub type RemoteCreateExecuteFuture<'call> = Pin<
    Box<
        dyn Future<Output = Result<ExecuteCreateSessionReply, RemoteCreateTransportError>>
            + Send
            + 'call,
    >,
>;

/// Runtime transport that looks up a connected target Mac's active enrollment (checking
/// `MacCallKind::CreateSession` capability) and executes `CallMac(CreateSession)`.
pub trait RemoteCreateMacTransport: Send + Sync {
    fn execute_session_call(
        &self,
        call: central_link_protocol::MacCall,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<central_link_protocol::MacCallReply, fleet_rpc::CallFailure>>
                + Send
                + '_,
        >,
    >;

    /// Returns the active enrollment of the currently connected socket for
    /// `(organization_id, target_machine_id)` iff it advertised `MacCallKind::CreateSession`.
    fn target_enrollment_for_create<'call>(
        &'call self,
        organization_id: &'call OrganizationId,
        target_machine_id: &'call MachineId,
    ) -> RemoteCreateLookupFuture<'call>;

    /// Sends `ExecuteCreateSession` to `target` over its live machine WebSocket and awaits
    /// the typed reply without holding Central's organization turn.
    fn execute_create_session<'call>(
        &'call self,
        target: CreateSessionTarget,
        request: ExecuteCreateSession,
    ) -> RemoteCreateExecuteFuture<'call>;
}

/// Fail-closed default transport used when a host has not wired live `CallMac(CreateSession)`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoRemoteCreateMacTransport;

impl RemoteCreateMacTransport for NoRemoteCreateMacTransport {
    fn execute_session_call(
        &self,
        _call: central_link_protocol::MacCall,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<central_link_protocol::MacCallReply, fleet_rpc::CallFailure>>
                + Send
                + '_,
        >,
    > {
        Box::pin(async { Err(fleet_rpc::CallFailure::NeverReached) })
    }
    fn target_enrollment_for_create<'call>(
        &'call self,
        _organization_id: &'call OrganizationId,
        _target_machine_id: &'call MachineId,
    ) -> RemoteCreateLookupFuture<'call> {
        Box::pin(async { Err(RemoteCreateTransportError::MachineOffline) })
    }

    fn execute_create_session<'call>(
        &'call self,
        _target: CreateSessionTarget,
        _request: ExecuteCreateSession,
    ) -> RemoteCreateExecuteFuture<'call> {
        Box::pin(async { Err(RemoteCreateTransportError::MachineOffline) })
    }
}
