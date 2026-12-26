//! Sessions made before managed accounts. Each opens on the path that created it, and
//! none ever moves to a managed account by itself.
use super::{
    ManagedEndpointBoot,
    older_antigravity_sessions::{OlderAccountOpener, OlderAntigravitySessions},
    older_session_worker::{OlderSessionWorker, OlderStart},
};
use crate::external_provider_supervisor::{
    ManagedDoorSaves, SessionStore, account_doors::unavailable,
    harness_connection::ApprovalInstaller,
};
use collaboration_protocol::{OperationId, SessionRef};
use std::sync::{Arc, atomic::AtomicBool};
use switchboard_harness_controller::external_provider_supervisor::account_doors::{
    DispatchLease, Door, DoorBuilder, DoorResult, EndpointAttachments, LoadTicket,
};
use tokio_util::sync::CancellationToken;

/// The older path of an endpoint's harness.
#[derive(Clone)]
pub(crate) enum OlderSessionsBoot {
    /// One worker on the Mac's own Claude settings and the local proxy.
    Claude(Result<OlderStart, String>),
    /// The account pool from before managed accounts, one program per account.
    Antigravity(OlderAccountOpener),
}

pub(in crate::external_provider_supervisor) enum OlderSessions {
    Claude {
        worker: Arc<OlderSessionWorker>,
        approvals: ApprovalInstaller,
    },
    Antigravity(Arc<OlderAntigravitySessions>),
}

fn id(target: &SessionRef) -> String {
    String::from(target.session_id.clone())
}

impl OlderSessions {
    pub(super) fn new(
        boot: &ManagedEndpointBoot,
        approvals: ApprovalInstaller,
        store: Arc<dyn SessionStore>,
        saves: Arc<ManagedDoorSaves>,
        join_failed: Arc<AtomicBool>,
    ) -> Self {
        match &boot.older {
            OlderSessionsBoot::Claude(start) => Self::Claude {
                worker: OlderSessionWorker::new(
                    start.clone(),
                    boot.clock.clone(),
                    saves,
                    join_failed,
                ),
                approvals,
            },
            OlderSessionsBoot::Antigravity(open) => {
                Self::Antigravity(OlderAntigravitySessions::new(
                    open.clone(),
                    boot.clock.clone(),
                    approvals,
                    store,
                    join_failed,
                ))
            }
        }
    }

    pub(in crate::external_provider_supervisor) fn live(&self) -> Vec<Door> {
        match self {
            Self::Claude { worker, .. } => worker.live().into_iter().collect(),
            Self::Antigravity(sessions) => sessions.live(),
        }
    }
    pub(in crate::external_provider_supervisor) fn door_for(
        &self,
        target: &SessionRef,
    ) -> Option<Door> {
        match self {
            Self::Claude { worker, .. } => worker.door_for(&id(target)),
            Self::Antigravity(sessions) => sessions.door_for(target),
        }
    }
    /// The account of the older pool that an open session runs under.
    pub(in crate::external_provider_supervisor) fn pool_account(
        &self,
        target: &SessionRef,
    ) -> Option<uuid::Uuid> {
        match self {
            Self::Claude { .. } => None,
            Self::Antigravity(sessions) => sessions.pool_account(target),
        }
    }
    /// Whether the session is open on its older path now.
    pub(in crate::external_provider_supervisor) fn holds(&self, target: &SessionRef) -> bool {
        match self {
            Self::Claude { worker, .. } => worker.dispatch(&id(target)).is_some(),
            Self::Antigravity(sessions) => sessions.door_for(target).is_some(),
        }
    }
    #[expect(
        clippy::result_large_err,
        reason = "The typed failure retains the full published operation payload."
    )]
    pub(in crate::external_provider_supervisor) async fn dispatch(
        &self,
        builder: DoorBuilder,
        target: &SessionRef,
        operation: &OperationId,
    ) -> DoorResult<Option<DispatchLease>> {
        match self {
            Self::Claude { worker, .. } => match worker.dispatch(&id(target)) {
                Some(Ok(())) => Ok(None),
                Some(Err(error)) => Err(unavailable(&error, operation, target)),
                None => Err(unavailable(
                    &"This older Claude session is not open. Open it again.",
                    operation,
                    target,
                )),
            },
            Self::Antigravity(sessions) => sessions.dispatch(builder, target, operation).await,
        }
    }
    #[expect(
        clippy::result_large_err,
        reason = "The typed failure retains the full published operation payload."
    )]
    pub(in crate::external_provider_supervisor) async fn load(
        &self,
        builder: DoorBuilder,
        target: &SessionRef,
        operation: &OperationId,
    ) -> DoorResult<(Option<DispatchLease>, Option<LoadTicket>)> {
        match self {
            Self::Claude { worker, approvals } => worker
                .load(&id(target), &builder, approvals.clone())
                .await
                .map(|ticket| (None, ticket))
                .map_err(|error| unavailable(&error, operation, target)),
            Self::Antigravity(sessions) => sessions.load(builder, target, operation).await,
        }
    }
    pub(in crate::external_provider_supervisor) fn install(&self, hooks: &EndpointAttachments) {
        match self {
            Self::Claude { worker, .. } => worker.install(hooks),
            Self::Antigravity(sessions) => sessions.install(hooks),
        }
    }
    /// Whether the session was open here.
    pub(in crate::external_provider_supervisor) fn close_session(
        &self,
        target: &SessionRef,
    ) -> bool {
        match self {
            Self::Claude { worker, .. } => worker.close_session(&id(target)),
            Self::Antigravity(sessions) => sessions.close_session(target),
        }
    }
    pub(super) async fn shutdown(&self) {
        match self {
            Self::Claude { worker, .. } => worker.shutdown().await,
            Self::Antigravity(sessions) => sessions.shutdown().await,
        }
    }
    pub(in crate::external_provider_supervisor) async fn finish_saves(
        &self,
        stop_now: &CancellationToken,
    ) {
        match self {
            // Its worker is registered with the endpoint's own saves.
            Self::Claude { .. } => {}
            Self::Antigravity(sessions) => sessions.finish_saves(stop_now).await,
        }
    }
    #[cfg(test)]
    pub(in crate::external_provider_supervisor) fn claude_worker_for_test(
        &self,
    ) -> Option<&Arc<OlderSessionWorker>> {
        match self {
            Self::Claude { worker, .. } => Some(worker),
            Self::Antigravity(_) => None,
        }
    }
}
