//! In-memory single-use SHA-256 grant store for cross-Mac remote session creation.
//!
//! Works identically on native Tokio Central and wasm32 Cloudflare Durable Objects with
//! zero Central SQL migrations. Grants are stored only as SHA-256 digests and automatically
//! removed on atomic consume, expiry, or RAII guard drop.

use crate::{
    CentralCreateGrantAuthority, CentralCreateGrantConsumer, ConsumedCentralCreateGrant,
    PendingGrantSettlementRecorder,
};
use central_engine_model::EngineTime;
use fleet_identity_protocol::{EnrollmentId, HarnessKind, OrganizationId, SessionCreateGrant};
use sha2::{Digest as _, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use workspace_ids::{CentralSessionId, MachineId, SessionId, WorkspaceId};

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
    pub authority: CentralCreateGrantAuthority,
    pub now: EngineTime,
    pub expires_at: EngineTime,
}

#[derive(Clone, Debug)]
struct StoredCreateGrant {
    organization_id: OrganizationId,
    target_machine_id: MachineId,
    target_enrollment_id: EnrollmentId,
    workspace_id: WorkspaceId,
    agent_program: HarnessKind,
    authority: CentralCreateGrantAuthority,
    expires_at: EngineTime,
    settlement: PendingGrantSettlementRecorder,
}

/// Thread-safe, wasm32-compatible single-use store of pending remote-create grants.
#[derive(Debug, Default)]
pub struct PendingRemoteCreateGrants {
    entries: Mutex<HashMap<[u8; 32], StoredCreateGrant>>,
}

/// RAII guard that revokes an unconsumed grant when the originating `CreateSession`
/// call finishes, times out, fails, or is cancelled, and cryptographically verifies
/// that a returned remote-create session was actually committed under THIS grant.
pub struct PendingCreateGrantGuard {
    store: Arc<PendingRemoteCreateGrants>,
    digest: [u8; 32],
    settlement: PendingGrantSettlementRecorder,
}

impl PendingCreateGrantGuard {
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
        let mut guard = self
            .store
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.remove(&self.digest);
    }
}

impl PendingRemoteCreateGrants {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record `grant` (stored only as its SHA-256 digest) bound to `binding`.
    /// Dropping the returned [`PendingCreateGrantGuard`] revokes the grant if still unconsumed.
    #[must_use]
    pub fn register(
        self: &Arc<Self>,
        grant: &SessionCreateGrant,
        binding: PendingCreateGrantBinding,
    ) -> PendingCreateGrantGuard {
        let digest = grant_digest(grant);
        let settlement = PendingGrantSettlementRecorder::new();
        let stored = StoredCreateGrant {
            organization_id: binding.organization_id,
            target_machine_id: binding.target_machine_id,
            target_enrollment_id: binding.target_enrollment_id,
            workspace_id: binding.workspace_id,
            agent_program: binding.agent_program,
            authority: binding.authority,
            expires_at: binding.expires_at,
            settlement: settlement.clone(),
        };
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries.retain(|_, entry| entry.expires_at > binding.now);
        entries.insert(digest, stored);
        PendingCreateGrantGuard {
            store: Arc::clone(self),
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
    fn consume_grant(
        &self,
        grant: &SessionCreateGrant,
        organization_id: &OrganizationId,
        target_machine_id: &MachineId,
        target_enrollment_id: &EnrollmentId,
        now: EngineTime,
    ) -> Option<ConsumedCentralCreateGrant> {
        let digest = grant_digest(grant);
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries.retain(|_, entry| entry.expires_at > now);
        let matches = entries.get(&digest).is_some_and(|entry| {
            &entry.organization_id == organization_id
                && &entry.target_machine_id == target_machine_id
                && &entry.target_enrollment_id == target_enrollment_id
                && entry.expires_at > now
        });
        if !matches {
            return None;
        }
        let entry = entries.remove(&digest)?;
        Some(ConsumedCentralCreateGrant {
            workspace_id: entry.workspace_id,
            agent_program: entry.agent_program,
            authority: entry.authority,
            settlement: entry.settlement,
        })
    }
}

fn grant_digest(grant: &SessionCreateGrant) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(grant.expose_secret().as_bytes());
    hasher.finalize().into()
}

#[cfg(test)]
#[path = "pending_create_grants_test.rs"]
mod tests;
