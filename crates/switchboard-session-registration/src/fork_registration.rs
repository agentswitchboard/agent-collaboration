//! Registration owns the exact binding until the fork caller accepts the child.
use super::{
    ProviderLaunchRegistration, ProviderSessionRegistration, RegistrationFailure,
    registration_state::RegistrationEndDuty,
};
use collaboration_protocol::SessionRef;
use switchboard_session_store_contracts::ProviderRegistrationAttachment;
use tokio_util::sync::CancellationToken;
use workspace_ids::CentralSessionId;

pub struct RegisteredFork {
    registrar: ProviderSessionRegistration,
    target: SessionRef,
    attachment: ProviderRegistrationAttachment,
    central_id: CentralSessionId,
}

impl ProviderLaunchRegistration {
    pub async fn register_fork(
        self,
        target: SessionRef,
        stopped: &CancellationToken,
    ) -> Result<RegisteredFork, RegistrationFailure> {
        let registrar = self.registrar.clone();
        let attachment = self.attachment.clone();
        let central_id = self.register_binding(target.clone(), stopped).await?;
        #[cfg(any(test, feature = "test-support"))]
        registrar.after_fork_save.reached().await;
        Ok(RegisteredFork {
            registrar,
            target,
            attachment,
            central_id,
        })
    }
}

impl RegisteredFork {
    pub async fn give_up(self, stopped: &CancellationToken) {
        // Hide the child even on a ready link while credential erasure retries.
        self.registrar.read_custody.withhold(&self.target);
        let _ = self
            .registrar
            .finish_live_end(
                &self.target,
                &self.attachment,
                RegistrationEndDuty::UncommittedBinding(self.central_id),
                stopped,
            )
            .await;
    }
}

#[cfg(any(test, feature = "test-support"))]
impl ProviderSessionRegistration {
    pub fn hold_after_fork_save_for_test(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.after_fork_save.hold()
    }
}
