use switchboard_account_contracts::{
    AccountProfile, AccountProfileId, AdapterPortError, CredentialClass, ExhaustionScope, PersonId,
    ProfileQuotaHealth,
};
use switchboard_account_machines::{PrincipalHealth, SelectionCandidate, evaluate_candidate};
use workspace_ids::SessionRef;

pub struct PoolRequest<'a> {
    pub scope: &'a ExhaustionScope,
    pub requester: &'a PersonId,
    pub limit_id: Option<&'a str>,
    /// The Host supplies active sessions. Their durable pins determine which are affected.
    pub active_sessions: &'a [SessionRef],
}
impl PoolRequest<'_> {
    pub(crate) fn allows(&self, profile: &AccountProfile) -> bool {
        profile.harness == self.scope.harness
            && profile.credential == self.scope.eligibility
            && self.authorized()
    }
    pub(crate) fn authorized(&self) -> bool {
        match &self.scope.eligibility {
            CredentialClass::Personal { owner_person_id } => owner_person_id == self.requester,
            CredentialClass::OrgCommercial { .. } => true,
        }
    }
    pub(crate) fn health(
        &self,
        c: &SelectionCandidate,
        now: i64,
    ) -> Result<(), switchboard_account_contracts::ProfileIneligibilityReason> {
        evaluate_candidate(self.scope.harness, c, self.requester, now, self.limit_id).map(|_| ())
    }
}

pub struct RuntimeStatus {
    pub principal: PrincipalHealth,
    pub runtime_alive: bool,
    pub cooldown_until_ms: Option<i64>,
}

/// Registered adapters own the local principal check and epoch-bound liveness.
/// A full read bootstraps health before the first observation after restart.
pub trait AccountAdapterRegistry: Send + Sync {
    fn runtime_status(
        &self,
        profile: &AccountProfile,
    ) -> impl Future<Output = Result<RuntimeStatus, AdapterPortError>> + Send;
    fn initial_quota(
        &self,
        profile: &AccountProfile,
    ) -> impl Future<Output = Result<ProfileQuotaHealth, AdapterPortError>> + Send;
}

pub(crate) fn loads(
    pool: &[SelectionCandidate],
) -> Vec<(
    AccountProfileId,
    switchboard_account_contracts::ProfileLoadSnapshot,
)> {
    pool.iter()
        .map(|c| (c.profile_id, c.load_snapshot))
        .collect()
}
