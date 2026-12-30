//! Applying authority is checked again at the human gate, independently of the grant receipt.
use crate::{ApprovalHolderScope, ApprovalStoreTransaction};
use approval_request_protocol::{
    ApprovalLeaseEndedReason as Reason, ApprovalLeaseState as State, ApprovalLeaseView,
    CentralTime, OfferedOptionId, Raise,
};
use central_storage::StoreFailure;
use fleet_signin::person_proof::FloorRevision;
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::workspace_membership::MembershipGeneration;

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub struct LeaseStanding {
    pub organization: FloorRevision,
    pub person: FloorRevision,
    pub membership: MembershipGeneration,
    pub workspace_auth_epoch: std::num::NonZeroU64,
}

pub trait ApprovalGrantorStanding<Transaction: ApprovalStoreTransaction> {
    fn standing(
        &self,
        transaction: &mut Transaction,
        workspace: &WorkspaceId,
        person: &PersonId,
    ) -> impl Future<Output = Result<Option<LeaseStanding>, StoreFailure>> + Send;
}

/// Live socket observation. Durable run registration alone is insufficient.
pub trait ApprovalRunCapabilities: Send + Sync {
    fn eligible_runs(&self) -> Vec<ApprovalHolderScope>;
    fn supports_lease(&self, scope: &ApprovalHolderScope) -> bool;
}

pub(crate) fn select_unique_allow_once_option(raise: &Raise) -> Option<OfferedOptionId> {
    raise.unique_allow_once_option().cloned()
}

#[derive(Clone, Debug)]
pub(crate) struct StoredLease {
    pub view: ApprovalLeaseView,
    pub issuer: LeaseStanding,
}

pub(crate) const fn terminal_state(reason: Reason) -> State {
    match reason {
        Reason::HardExpiry | Reason::RouterExpired | Reason::RouterRunRetired => State::Expired,
        Reason::RevokedByPerson | Reason::AuthorityStandingChanged => State::Revoked,
        Reason::TargetSessionEnded => State::TargetEnded,
    }
}

#[cfg(test)]
#[path = "approval_lease_lifecycle_test.rs"]
mod tests;

impl StoredLease {
    pub fn invalidation(&self, now: CentralTime, current: Option<LeaseStanding>) -> Option<Reason> {
        if self.view.ended_at.is_some() {
            return None;
        }
        if now >= self.view.hard_expires_at {
            return Some(Reason::HardExpiry);
        }
        (current != Some(self.issuer)).then_some(Reason::AuthorityStandingChanged)
    }

    pub fn arm(&mut self, now: CentralTime) -> bool {
        if self.view.ended_at.is_some()
            || now < self.view.granted_at
            || now >= self.view.hard_expires_at
        {
            return false;
        }
        self.view.state = State::Active;
        true
    }

    pub fn end(&mut self, reason: Reason, now: CentralTime) -> bool {
        if self.view.ended_at.is_some() {
            return false;
        }
        self.view.state = terminal_state(reason);
        self.view.ended_at = Some(now.max(self.view.granted_at));
        self.view.ended_reason = Some(reason);
        self.view.armed_run_count = 0;
        true
    }
}
