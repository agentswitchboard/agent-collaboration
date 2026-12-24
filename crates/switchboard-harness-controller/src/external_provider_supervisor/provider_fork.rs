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
            return ForkReply::Lost;
        };
        let Some(tokens) = &self.inner.mcp_tokens else {
            return ForkReply::Lost;
        };
        let Ok((auth, pending)) =
            tokens.mint_for_create(parent.endpoint.clone(), OperationId::generate())
        else {
            return ForkReply::Lost;
        };
        let mut setup = crate::provider_session_setup::restore_setup(
            &self.work_roots_for(&parent.endpoint),
            PathBuf::from(String::from(record.working_directory)),
            &record.resume,
        );
        setup.mcp_session_auth = Some(auth);
        let Some(mode) = record.resume.requested_mode else {
            return ForkReply::Lost;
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
        // ACP owns disposal if the fork or its mode change answers after this wait.
        let Ok(reply) = router_clock::timeout(
            self.inner.clock.as_ref(),
            Duration::from_secs(50),
            connection.fork_session(opening),
        )
        .await
        else {
            return ForkReply::Lost;
        };
        let ForkReply::Created(child) = reply else {
            return reply;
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
        let _cancel_on_drop = abandoned.drop_guard();
        let (offer, receive) = tokio::sync::oneshot::channel();
        self.inner.operation_tasks.spawn(async move {
            let Ok(give_up) = registration.register_fork(target.clone(), &stop).await else {
                drop(offer);
                connection.discard_fork(child.0).await;
                return;
            };
            // A queued offer can still be dropped by a timing-out receiver.
            // Only its acknowledgement transfers ownership to the caller.
            let (accept, accepted) = tokio::sync::oneshot::channel();
            if !stop.is_cancelled() && !offer.is_closed() && pending(target, 1).is_some() {
                if offer.send((child.clone(), accept)).is_ok() && accepted.await.is_ok() {
                    return;
                }
            } else {
                drop(offer);
            }
            give_up.await;
            connection.discard_fork(child.0).await;
        });
        match router_clock::timeout(self.inner.clock.as_ref(), Duration::from_secs(10), receive)
            .await
        {
            Ok(Ok((child, accept))) => match accept.send(()) {
                Ok(()) => ForkReply::Created(child),
                Err(()) => ForkReply::Lost,
            },
            _ => ForkReply::Lost,
        }
    }
}
