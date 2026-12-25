//! The command task waits for the pinned harness, then runs ordinary session registration.
use super::ExternalProviderSupervisor;
use crate::session_authority::ProviderLaunchRegistration;
use collaboration_protocol::{OperationId, SessionRef};
use std::path::PathBuf;
use switchboard_harness_contracts::{ForkOpening, ForkReply, HarnessSessionId};
use switchboard_session_store_contracts::ProviderSessionRecord;

impl ExternalProviderSupervisor {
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
        let reply = connection.fork_session(opening).await;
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
        let stop = &self.inner.central_registration_stop;
        if registration
            .register_opening(target.clone(), stop)
            .await
            .is_err()
        {
            connection.discard_fork(child.0).await;
            return ForkReply::Lost;
        }
        if pending(target, 1).is_none() {
            tracing::warn!("registered fork has no live MCP binding");
        }
        ForkReply::Created(child)
    }
}
