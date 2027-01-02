//! In-memory single-use SHA-512 grant store for cross-Mac remote session creation.
//!
//! Works identically on native Tokio Central and wasm32 Cloudflare Durable Objects with
//! zero Central SQL migrations. Grants are stored only as SHA-512 digests and automatically
//! removed on atomic consume, expiry, or RAII guard drop.

use crate::{
    CentralCreateGrantAuthority, PendingGrantSettlementRecorder, SettledRemoteCreateGrant,
};
use central_engine_model::EngineTime;
use fleet_identity_protocol::{EnrollmentId, HarnessKind, OrganizationId, SessionCreateGrant};
use sha2::{Digest as _, Sha512};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use workspace_ids::{CentralSessionId, MachineId, SessionId, WorkspaceId};

/// Deferred commit handle returned by `SessionService::register_with_grants_staged`.
///
/// Call [`Self::record_committed`] ONLY after the surrounding SQL transaction commits.
#[derive(Debug)]
pub struct PendingGrantCommit {
    reservation: GrantReservation,
    settled: SettledRemoteCreateGrant,
}

impl PendingGrantCommit {
    #[must_use]
    pub(crate) const fn new(
        reservation: GrantReservation,
        settled: SettledRemoteCreateGrant,
    ) -> Self {
        Self {
            reservation,
            settled,
        }
    }

    pub fn record_committed(self) {
        self.reservation.commit(self.settled);
    }

    pub fn record_rolled_back(self) {
        self.reservation.rollback();
    }
}

/// A read never confers permission to write. Only the matching reservation does.
pub trait CentralCreateGrantConsumer: Send + Sync {
    /// Observe `grant` iff it exists, has not expired at `now`, and matches
    /// `(organization_id, target_machine_id, target_enrollment_id)`.
    fn observe_grant(
        &self,
        grant: &SessionCreateGrant,
        organization_id: &OrganizationId,
        target_machine_id: &MachineId,
        target_enrollment_id: &EnrollmentId,
        now: EngineTime,
    ) -> Option<crate::ObservedCreateGrant>;
}

/// Default consumer that refuses every central create grant.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoCentralCreateGrants;

impl CentralCreateGrantConsumer for NoCentralCreateGrants {
    fn observe_grant(
        &self,
        _grant: &SessionCreateGrant,
        _organization_id: &OrganizationId,
        _target_machine_id: &MachineId,
        _target_enrollment_id: &EnrollmentId,
        _now: EngineTime,
    ) -> Option<crate::ObservedCreateGrant> {
        None
    }
}

/// Default lifetime of a single-use central remote-create grant (60 seconds).
pub const DEFAULT_REMOTE_CREATE_GRANT_TTL_MS: i64 = 60_000;

/// Exact scope bound into a newly minted single-use central remote-create grant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingCreateGrantBinding {
    pub organization_id: OrganizationId,
    pub target_machine_id: MachineId,
    pub target_enrollment_id: EnrollmentId,
    pub workspace_id: WorkspaceId,
    pub agent_program: HarnessKind,
    pub execution: fleet_identity_protocol::SessionStartExecution,
    pub authority: CentralCreateGrantAuthority,
    pub now: EngineTime,
    pub expires_at: EngineTime,
}

type DigestKey = [u8; 64];
type Entries = Arc<Mutex<HashMap<DigestKey, StoredCreateGrant>>>;

#[derive(Debug)]
struct StoredCreateGrant {
    binding: Arc<PendingCreateGrantBinding>,
    settlement: PendingGrantSettlementRecorder,
    state: GrantState,
}

#[derive(Debug)]
enum GrantState {
    Pending(Arc<()>),
    Reserved(Arc<()>),
}

#[derive(Debug, Default)]
pub struct PendingRemoteCreateGrants {
    entries: Entries,
}

/// Both tokens must match. A new issue or a rolled-back claim invalidates earlier observations.
#[derive(Debug)]
pub struct ObservedCreateGrant {
    pub(crate) binding: Arc<PendingCreateGrantBinding>,
    version: Arc<()>,
    entries: Entries,
    digest: DigestKey,
}

impl ObservedCreateGrant {
    pub(crate) fn reserve(&self, now: EngineTime) -> Option<GrantReservation> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stored = entries.get_mut(&self.digest)?;
        if stored.binding.expires_at <= now
            || !Arc::ptr_eq(&stored.binding, &self.binding)
            || !matches!(&stored.state, GrantState::Pending(version) if Arc::ptr_eq(version,&self.version))
        {
            return None;
        }
        let claim = Arc::new(());
        stored.state = GrantState::Reserved(Arc::clone(&claim));
        Some(GrantReservation {
            entries: Arc::clone(&self.entries),
            digest: self.digest,
            claim,
            settlement: stored.settlement.clone(),
        })
    }
}

/// Dropping an unresolved reservation deliberately leaves it fenced. Only
/// a definite rollback can make this issue available again.
#[derive(Debug)]
pub(crate) struct GrantReservation {
    entries: Entries,
    digest: DigestKey,
    claim: Arc<()>,
    settlement: PendingGrantSettlementRecorder,
}

impl GrantReservation {
    fn owns(&self, entry: &StoredCreateGrant) -> bool {
        matches!(&entry.state, GrantState::Reserved(token) if Arc::ptr_eq(token, &self.claim))
    }

    pub(crate) fn rollback(self) {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = entries
            .get_mut(&self.digest)
            .filter(|entry| self.owns(entry))
        {
            entry.state = GrantState::Pending(Arc::new(()));
        }
    }

    pub(crate) fn commit(self, settled: SettledRemoteCreateGrant) {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if entries
            .get(&self.digest)
            .is_some_and(|entry| self.owns(entry))
        {
            entries.remove(&self.digest);
        }
        self.settlement.record_committed(settled);
    }
}

/// RAII guard that revokes an unconsumed grant when the originating `CreateSession`
/// call finishes, times out, fails, or is cancelled, and cryptographically verifies
/// that a returned remote-create session was actually committed under THIS grant.
pub struct PendingCreateGrantGuard {
    revoke_on_drop: bool,
    store: Arc<PendingRemoteCreateGrants>,
    issue: Arc<PendingCreateGrantBinding>,
    digest: DigestKey,
    settlement: PendingGrantSettlementRecorder,
}

impl PendingCreateGrantGuard {
    /// Asynchronous admission precedes registration. Leave the issue consumable
    /// until the registration transaction commits or the original deadline passes.
    pub fn retain_until_expiry(mut self) {
        self.revoke_on_drop = false;
    }
    /// Returns `true` iff THIS exact grant was consumed by `RegisterFleetSession` AND
    /// the organization SQL transaction committed a new session matching
    /// `(central_session_id, target_machine_id, agent_session_id)`.
    #[must_use]
    pub fn verify_settled(
        &self,
        central_session_id: &CentralSessionId,
        target_machine_id: &MachineId,
        agent_session_id: &SessionId,
    ) -> bool {
        self.settlement
            .verify(central_session_id, target_machine_id, agent_session_id)
    }
}

impl Drop for PendingCreateGrantGuard {
    fn drop(&mut self) {
        if !self.revoke_on_drop {
            return;
        }
        let mut guard = self
            .store
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard
            .get(&self.digest)
            .is_some_and(|entry| Arc::ptr_eq(&entry.binding, &self.issue))
        {
            guard.remove(&self.digest);
        }
    }
}

impl PendingRemoteCreateGrants {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record `grant` (stored only as its SHA-512 digest) bound to `binding`.
    /// Dropping the returned [`PendingCreateGrantGuard`] revokes the grant if still unconsumed.
    #[must_use]
    pub fn register(
        self: &Arc<Self>,
        grant: &SessionCreateGrant,
        binding: PendingCreateGrantBinding,
    ) -> PendingCreateGrantGuard {
        let digest = grant_digest(grant);
        let settlement = PendingGrantSettlementRecorder::new();
        let issue = Arc::new(binding);
        let stored = StoredCreateGrant {
            binding: Arc::clone(&issue),
            state: GrantState::Pending(Arc::new(())),
            settlement: settlement.clone(),
        };
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries.retain(|_, entry| entry.binding.expires_at > issue.now);
        entries.insert(digest, stored);
        PendingCreateGrantGuard {
            revoke_on_drop: true,
            store: Arc::clone(self),
            issue,
            digest,
            settlement,
        }
    }

    #[cfg(test)]
    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}

impl CentralCreateGrantConsumer for PendingRemoteCreateGrants {
    fn observe_grant(
        &self,
        grant: &SessionCreateGrant,
        organization_id: &OrganizationId,
        target_machine_id: &MachineId,
        target_enrollment_id: &EnrollmentId,
        now: EngineTime,
    ) -> Option<ObservedCreateGrant> {
        let digest = grant_digest(grant);
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries.retain(|_, entry| entry.binding.expires_at > now);
        let stored = entries.get(&digest)?;
        let binding = &stored.binding;
        if &binding.organization_id != organization_id
            || &binding.target_machine_id != target_machine_id
            || &binding.target_enrollment_id != target_enrollment_id
        {
            return None;
        }
        let GrantState::Pending(version) = &stored.state else {
            return None;
        };
        Some(ObservedCreateGrant {
            binding: Arc::clone(binding),
            version: Arc::clone(version),
            entries: Arc::clone(&self.entries),
            digest,
        })
    }
}

fn grant_digest(grant: &SessionCreateGrant) -> DigestKey {
    let mut hasher = Sha512::new();
    hasher.update(grant.expose_secret().as_bytes());
    hasher.finalize().into()
}

#[cfg(test)]
#[path = "pending_create_grants_test.rs"]
mod tests;
