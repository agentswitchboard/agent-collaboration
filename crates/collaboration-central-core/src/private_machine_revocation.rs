//! Apply an admitted person's machine revocation with the caller's floor guards in one org turn.
use crate::WorkspaceRuntime;
use central_storage::{GuardedStatement, StoreFailure};
use fleet_contracts::{AdmittedRevoke, MachineEnrollmentRevocationResult as ResultKind};
use fleet_identity_protocol::EnrollmentId;
use fleet_machine_login::{PreparedEnrollmentRevocation, policy::DecisionTime};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Ends one enrollment for an admitted person, commits it with the caller's
    /// floor guards, then closes the machine's links. The caller holds the
    /// central turn.
    ///
    /// `AlarmUnpublishable` here means the revocation committed and the
    /// machine's links were closed; the caller must not report it as a
    /// rollback.
    pub(crate) async fn revoke_machine_enrollment(
        &self,
        authority: AdmittedRevoke,
        enrollment_id: &EnrollmentId,
        mut statements: Vec<GuardedStatement>,
        now_ms: i64,
    ) -> Result<ResultKind, StoreFailure> {
        let prepared = self
            .machine_login_service()
            .prepare_revoke_enrollment(authority, enrollment_id, DecisionTime { now_ms })
            .await?;
        let machines_changed = matches!(&prepared, PreparedEnrollmentRevocation::Revoked(plan) if plan.machines_changed);
        let (result, invalidation) = match prepared {
            PreparedEnrollmentRevocation::NotFound => (ResultKind::NotFound {}, None),
            PreparedEnrollmentRevocation::AlreadyEnded => (ResultKind::AlreadyEnded {}, None),
            PreparedEnrollmentRevocation::Revoked(revocation) => {
                let (_, invalidation, effects) = revocation.into_applying();
                statements.extend(effects);
                (ResultKind::Revoked {}, Some(invalidation))
            }
        };
        let committed = self
            .apply_machine_login_write(statements, invalidation.as_ref(), machines_changed)
            .await?;
        // The revocation is durable once committed, even when its engine alarm
        // failed to publish afterwards, so the machine's links close either way.
        if let Some(invalidation) = invalidation {
            (self.enrollment_invalidated)(invalidation);
        }
        committed.into_result()?;
        Ok(result)
    }
}
