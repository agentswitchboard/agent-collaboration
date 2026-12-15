//! Success-only state for one CentralObject lifetime. The owning object
//! serializes each miss with the operation that fills it.
use central_storage::StoreFailure;
use collaboration_central_core::CentralOrganizationIdentity;
use fleet_identity_protocol::OrganizationId;

#[derive(Default)]
pub(super) struct MigrateGateState {
    migrated: bool,
}

impl MigrateGateState {
    pub(super) fn is_migrated(&self) -> bool {
        self.migrated
    }

    pub(super) fn record_attempt(
        &mut self,
        result: Result<(), StoreFailure>,
    ) -> Result<(), StoreFailure> {
        result?;
        self.migrated = true;
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn invalidate(&mut self) {
        self.migrated = false;
    }
}

#[derive(Default)]
pub(super) struct StampedOrgCacheState {
    stamped: Option<OrganizationId>,
}

impl StampedOrgCacheState {
    pub(super) fn cached_match(&self, expected: &OrganizationId) -> Option<bool> {
        self.stamped.as_ref().map(|id| id == expected)
    }

    // Provisioning may follow an unstamped read. A production replacement
    // changes the statement but preserves the stamp's organization ID.
    pub(super) fn observe(
        &mut self,
        expected: &OrganizationId,
        identity: CentralOrganizationIdentity,
    ) -> bool {
        match identity {
            CentralOrganizationIdentity::Unprovisioned => true,
            CentralOrganizationIdentity::Stamped { organization_id } => {
                if &organization_id != expected {
                    return false;
                }
                self.stamped = Some(organization_id);
                true
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn invalidate(&mut self) {
        self.stamped = None;
    }
}

#[cfg(test)]
#[path = "workspace_central_caches_test.rs"]
mod tests;
