use crate::{ManagedEndpoint, SessionDesiredState, SessionStoreError, decode_pin, valid_pin};
use collaboration_protocol::{
    ProviderIdentity, ProviderKind, ProviderRequestedPolicy, ProviderWorkingDirectory, SessionRef,
};

/// The store checks the form; the Host decides which account it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordedAccountProfileId(uuid::Uuid);

impl RecordedAccountProfileId {
    #[must_use]
    pub fn as_uuid(self) -> uuid::Uuid {
        self.0
    }
}

impl TryFrom<uuid::Uuid> for RecordedAccountProfileId {
    type Error = SessionStoreError;

    fn try_from(id: uuid::Uuid) -> Result<Self, Self::Error> {
        if valid_pin(id) {
            Ok(Self(id))
        } else {
            Err(SessionStoreError::InvalidRecord)
        }
    }
}

impl TryFrom<String> for RecordedAccountProfileId {
    type Error = SessionStoreError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        decode_pin(Some(raw))?
            .map(Self)
            .ok_or(SessionStoreError::InvalidRecord)
    }
}

impl From<RecordedAccountProfileId> for String {
    fn from(id: RecordedAccountProfileId) -> Self {
        id.0.to_string()
    }
}

/// A missing row has no path. Only a stored NULL selects the pre-account home.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SavedSessionPath {
    Account(RecordedAccountProfileId),
    BeforeAccounts,
}

impl From<Option<RecordedAccountProfileId>> for SavedSessionPath {
    fn from(profile: Option<RecordedAccountProfileId>) -> Self {
        profile.map_or(Self::BeforeAccounts, Self::Account)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderSessionRecord {
    pub account_profile_id: Option<RecordedAccountProfileId>,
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
/// (D1 R18; owner Decision 3, option A): the mode it was asked to start in,
/// the work roots its creator named, and its scratch folder. A session
/// recorded before these were kept has none of them, and a resume keeps the
/// fallback: no Router allowance, every request asks the approver.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProviderSessionResumeInputs {
    pub requested_mode: Option<String>,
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
        // Only the older Antigravity account pool pins with this id. A session on a
        // managed account is pinned by `account_profile_id` alone.
        let of_antigravity = String::from(self.target.endpoint.endpoint_id.clone())
            == ProviderKind::Antigravity.canonical_endpoint_id();
        if self.antigravity_account_id.is_some() && !of_antigravity {
            return Err(SessionStoreError::InvalidRecord);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "provider_session_record_test.rs"]
mod tests;
