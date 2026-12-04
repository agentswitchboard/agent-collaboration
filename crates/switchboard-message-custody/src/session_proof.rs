//! Custody borrows current session proof from the process that owns its sealed binding.
use central_link_protocol::SessionRequestProof;
use std::{future::Future, pin::Pin};
use workspace_ids::SessionRef;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum RequestSessionProofRefusal {
    #[error("the caller does not have a current registered session")]
    NotRegistered,
    #[error("session proof custody is temporarily unavailable")]
    TemporarilyUnavailable,
}

pub type RequestSessionProofFuture<'call> = Pin<
    Box<
        dyn Future<Output = Result<SessionRequestProof, RequestSessionProofRefusal>> + Send + 'call,
    >,
>;
pub type LocalSessionBindingFuture<'call> =
    Pin<Box<dyn Future<Output = Result<(), RequestSessionProofRefusal>> + Send + 'call>>;

pub trait RequestSessionProofProvider: Send + Sync {
    /// Check durable local standing after admission without opening the secret.
    fn current_local_binding<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> LocalSessionBindingFuture<'call>;

    fn current_proof<'call>(
        &'call self,
        address: &'call SessionRef,
    ) -> RequestSessionProofFuture<'call>;
}
