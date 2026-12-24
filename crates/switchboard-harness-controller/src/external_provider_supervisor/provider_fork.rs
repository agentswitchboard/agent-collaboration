//! A fork runs on the parent's pinned harness. The caller's wait is bounded
//! independently of the lifetime of the registration and cleanup tasks.
use super::ExternalProviderSupervisor;
use crate::session_authority::ProviderLaunchRegistration;
use collaboration_protocol::{OperationId, SessionRef};
use std::{path::PathBuf, time::Duration};
use switchboard_harness_contracts::{
    ForkOpening, ForkReply, HarnessSessionId, PrivateConversation,
};
use switchboard_session_store_contracts::ProviderSessionRecord;

impl ExternalProviderSupervisor {
    pub async fn private_conversation(
        &self,
        record: &ProviderSessionRecord,
    ) -> Option<Box<dyn PrivateConversation>> {
        let runtime = self.inner.for_session(&record.target)?;
        let cwd = PathBuf::from(String::from(record.working_directory.clone()));
        runtime.connection.private_conversation(cwd).await
    }

    pub fn bounded_fork_record(
        &self,
        mut record: ProviderSessionRecord,
    ) -> Option<ProviderSessionRecord> {
        let provider = self.provider_kind_for(&record.target.endpoint)?;
        let mode = record.resume.requested_mode.as_deref()?;
        if collaboration_contracts::is_full_access_mode(provider, mode) {
            record.resume.requested_mode = Some("auto".to_owned());
        }
        Some(record)
    }

    pub async fn fork_provider_session(
        &self,
        record: ProviderSessionRecord,
        registration: ProviderLaunchRegistration,
        abandoned: tokio_util::sync::CancellationToken,
    ) -> ForkReply {
        let parent = record.target;
        let Some(runtime) = self.inner.for_session(&parent) else {
            return ForkReply::Unsupported;
        };
        let Some(tokens) = &self.inner.mcp_tokens else {
            return ForkReply::Unsupported;
        };
        let Ok((auth, pending)) =
            tokens.mint_for_create(parent.endpoint.clone(), OperationId::generate())
        else {
            return ForkReply::Unsupported;
        };
        let mut setup = crate::provider_session_setup::restore_setup(
            &self.work_roots_for(&parent.endpoint),
            PathBuf::from(String::from(record.working_directory)),
            &record.resume,
        );
        setup.mcp_session_auth = Some(auth);
        let Some(mode) = record.resume.requested_mode else {
            return ForkReply::Unsupported;
        };
        let opening = ForkOpening {
            parent: HarnessSessionId(String::from(parent.session_id)),
            setup,
            mode,
        };
        if registration.validate_launch_link().is_err() {
            return ForkReply::Lost;
        }
        let connection = runtime.connection.clone();
        let ForkReply::Created(child) = connection.fork_session(opening).await else {
            return ForkReply::Lost;
        };
        let Ok(session_id) = child.0.clone().try_into() else {
            connection.discard_fork(child.0).await;
            return ForkReply::Lost;
        };
        let target = SessionRef {
            endpoint: parent.endpoint,
            session_id,
        };
        let stop = self.inner.central_registration_stop.child_token();
        let cancelled = abandoned.clone().drop_guard();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.inner.operation_tasks.spawn(async move {
            let registered = registration.register_opening(target.clone(), &stop).await;
            if registered.is_err()
                || abandoned.is_cancelled()
                || stop.is_cancelled()
                || pending(target, 1).is_none()
            {
                let _ = tx.send(ForkReply::Lost);
                connection.discard_fork(child.0).await;
            } else {
                let _ = tx.send(ForkReply::Created(child));
            }
        });
        let result =
            router_clock::timeout(self.inner.clock.as_ref(), Duration::from_secs(10), rx).await;
        drop(cancelled);
        result.ok().and_then(Result::ok).unwrap_or(ForkReply::Lost)
    }
}
