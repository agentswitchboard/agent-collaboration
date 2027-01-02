//! The command task waits for the pinned harness, then runs ordinary session registration.
use super::ExternalProviderSupervisor;
use crate::session_authority::{ProviderLaunchRegistration, RegistrationDisposition};
use collaboration_protocol::{OperationId, SessionRef};
use std::path::PathBuf;
use switchboard_harness_contracts::{ForkOpening, ForkReply, HarnessSessionId};
use switchboard_session_store_contracts::ProviderSessionRecord;

impl ExternalProviderSupervisor {
    pub fn bounded_fork_record(
        &self,
        mut record: ProviderSessionRecord,
    ) -> Option<ProviderSessionRecord> {
        // The child inherits a history even before its first local prompt.
        record.resume.empty_unprompted = false;
        let provider = self.provider_kind_for(&record.target.endpoint)?;
        if provider == collaboration_protocol::ProviderKind::Codex {
            record
                .resume
                .requested_mode
                .get_or_insert_with(|| "default".to_owned());
        }
        let mode = record.resume.requested_mode.as_deref()?;
        if collaboration_contracts::is_full_access_mode(provider, mode) {
            record.resume.requested_mode = Some("auto".to_owned());
        }
        Some(record)
    }

    #[must_use]
    pub fn supports_cut_fork(&self, endpoint: &collaboration_protocol::EndpointRef) -> bool {
        self.provider_kind_for(endpoint) == Some(collaboration_protocol::ProviderKind::ClaudeCode)
    }
    pub async fn fork_provider_session(
        &self,
        record: ProviderSessionRecord,
        cut_message_id: Option<String>,
        registration: ProviderLaunchRegistration,
    ) -> ForkReply {
        let parent = record.target;
        let Some(entry) = self.inner.endpoints.get(&parent.endpoint) else {
            return ForkReply::NotAsked;
        };
        let operation = OperationId::generate();
        let (runtime, _lease) = if let Some(pool) = entry.pool() {
            match pool
                .fork_worker(
                    self.inner.door_builder(entry),
                    &parent,
                    &operation,
                    record.antigravity_account_id,
                )
                .await
            {
                Ok(worker) => worker,
                Err(_) => return ForkReply::NotAsked,
            }
        } else if let Some(runtime) = entry.single() {
            (runtime.clone(), None)
        } else {
            return ForkReply::NotAsked;
        };
        if runtime.retirement.is_cancelled() {
            return ForkReply::NotAsked;
        }
        let Some(tokens) = &self.inner.mcp_tokens else {
            tracing::warn!("cannot fork without token custody");
            return ForkReply::NotAsked;
        };
        let Ok((auth, pending)) = tokens.mint_for_create(parent.endpoint.clone(), operation) else {
            tracing::warn!("could not mint the fork credential");
            return ForkReply::NotAsked;
        };
        let mut setup = crate::provider_session_setup::restore_setup(
            &self.work_roots_for(&parent.endpoint),
            PathBuf::from(String::from(record.working_directory)),
            record.requested_policy.access,
            &record.resume,
        );
        setup.mcp_session_auth = Some(auth);
        let Some(mode) = record.resume.requested_mode else {
            tracing::warn!("cannot fork without a bounded mode");
            return ForkReply::NotAsked;
        };
        let opening = ForkOpening {
            cut_message_id,
            parent: HarnessSessionId(String::from(
                record
                    .resume
                    .provider_resume_session_id
                    .unwrap_or(parent.session_id),
            )),
            setup,
            mode,
        };
        if let Err(failure) = registration.validate_launch_link() {
            tracing::warn!(cause = failure.message, "fork launch link unavailable");
            return ForkReply::NotAsked;
        }
        let connection = runtime.connection.clone();
        let reply = connection.fork_session(opening).await;
        let ForkReply::Created(child) = reply else {
            return reply;
        };
        let Ok(session_id) = child.0.clone().try_into() else {
            tracing::warn!("agent returned an invalid fork session id");
            connection.discard_fork(child.0).await;
            return ForkReply::Refused;
        };
        let target = SessionRef {
            endpoint: parent.endpoint,
            session_id,
        };
        let stop = &self.inner.central_registration_stop;
        if let Err(failure) = registration.register_opening(target.clone(), stop).await {
            tracing::warn!(cause = failure.message, "fork registration failed");
            connection.discard_fork(child.0).await;
            return match failure.disposition {
                RegistrationDisposition::Stopping => ForkReply::Lost,
                RegistrationDisposition::CentralRefused => ForkReply::Refused,
                RegistrationDisposition::NotKept => ForkReply::NotKept,
            };
        }
        if pending(target, 1).is_none() {
            tracing::warn!("registered fork has no live MCP binding");
        }
        ForkReply::Created(child)
    }
}
