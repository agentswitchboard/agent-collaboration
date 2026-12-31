use crate::{ManagedEndpoint, SessionDesiredState, SessionStoreError};
use collaboration_protocol::{
    ProviderIdentity, ProviderKind, ProviderRequestedPolicy, ProviderWorkingDirectory, SessionRef,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderSessionRecord {
    pub target: SessionRef,
    pub desired_state: SessionDesiredState,
    pub antigravity_account_id: Option<uuid::Uuid>,
    pub working_directory: ProviderWorkingDirectory,
    pub requested_policy: ProviderRequestedPolicy,
    pub created_by: ProviderIdentity,
    pub approver: ProviderIdentity,
    pub updated_at_ms: i64,
    /// What a resume needs to rebuild the session's setup.
    pub resume: ProviderSessionResumeInputs,
}

/// What a resumed session needs to rebuild the setup it was created with
/// (D1 R18; owner Decision 3, option A): confirmed settings, the work roots
/// its creator named, and its scratch folder. A session
/// recorded before these were kept has none of them, and a resume keeps the
/// fallback: no Router allowance, every request asks the approver.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProviderSessionResumeInputs {
    /// Only a fresh Router create establishes this fact. Operation retention
    /// prunes prompt rows and forks inherit history without any prompt rows.
    pub empty_unprompted: bool,
    /// Inner conversation to load after a provider reset. The Router target stays unchanged.
    pub provider_resume_session_id: Option<collaboration_protocol::SessionId>,
    pub requested_mode: Option<String>,
    pub requested_model: Option<String>,
    pub requested_effort: Option<String>,
    pub work_roots: Option<Vec<ProviderWorkingDirectory>>,
    pub scratch_folder: Option<ProviderWorkingDirectory>,
}

/// A separate update keeps an older session snapshot from replacing newer activity.
pub trait ProviderTurnHistory {
    fn read_end<'a>(&'a mut self, target: &'a SessionRef) -> crate::StoreFuture<'a, Option<i64>>;
    fn save_end<'a>(
        &'a mut self,
        target: &'a SessionRef,
        ended_at_ms: i64,
    ) -> crate::StoreFuture<'a, ()>;
}
impl ProviderSessionRecord {
    pub async fn last_real_turn_ended_at(
        &self,
        store: &mut impl ProviderTurnHistory,
    ) -> Result<Option<i64>, SessionStoreError> {
        store.read_end(&self.target).await
    }
    pub async fn record_last_real_turn_ended_at(
        &self,
        store: &mut impl ProviderTurnHistory,
        ended_at_ms: i64,
    ) -> Result<(), SessionStoreError> {
        store.save_end(&self.target, ended_at_ms).await
    }

    pub fn is_legacy_unpinned_antigravity(&self) -> bool {
        self.antigravity_account_id.is_none()
            && ManagedEndpoint::parse(&String::from(self.target.endpoint.endpoint_id.clone()))
                == Some(ManagedEndpoint::Provider(ProviderKind::Antigravity))
    }

    pub fn validate_common(&self) -> Result<(), SessionStoreError> {
        let endpoint_id = String::from(self.target.endpoint.endpoint_id.clone());
        // Grok has a local account door but no ACP registration.
        if endpoint_id != "grok-local" && ManagedEndpoint::parse(&endpoint_id).is_none() {
            return Err(SessionStoreError::InvalidRecord);
        }
        if self
            .antigravity_account_id
            .is_some_and(|pin| !crate::provider_operation_record::valid_pin(pin))
            || self.created_by.session().is_some_and(|session| {
                session.endpoint.service_id != self.target.endpoint.service_id
            })
            || self.approver.session().is_some_and(|session| {
                session.endpoint.service_id != self.target.endpoint.service_id
            })
            || self.updated_at_ms < 0
            || matches!(self.desired_state, SessionDesiredState::Closed { closed_at_ms } if closed_at_ms < 0)
        {
            return Err(SessionStoreError::InvalidRecord);
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), SessionStoreError> {
        self.validate_common()?;
        let needs_account_pin = String::from(self.target.endpoint.endpoint_id.clone())
            == ProviderKind::Antigravity.canonical_endpoint_id();
        if needs_account_pin != self.antigravity_account_id.is_some() {
            return Err(SessionStoreError::InvalidRecord);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "provider_session_record_test.rs"]
mod tests;
