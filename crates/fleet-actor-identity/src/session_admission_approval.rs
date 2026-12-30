//! Admit a register whose creator is a `session_admission` approval
//! (`initiative/D119`, owner decision P1). Inside the registration
//! transaction the approval must be approved, unused and unexpired, and name
//! exactly this machine, enrollment, chat, harness and workspace; its approver
//! must still be the machine's enrolled owner, stand active in Sign-in at the
//! organization and person revisions the approval pinned when it was raised,
//! and be an active member with `UseMachines` in the workspace. The register service
//! uses it only when the register writes the new session.
//!
//! A crash-recovery register (D95, `rotate-never-used-secret`) may name the
//! same approval after it was used, when Central created the session but the
//! Mac never saved its secret: under the same binding and live gate, and only
//! for a live session that approver created whose secret was never confirmed,
//! the secret rotates and the approval stays used exactly once.
use super::{SessionLookupScope, SessionService};
use crate::session_repository::session_admission_repository::StoredAdmissionApproval;
use crate::{RecordedSessionCreator, SecretBindingState, SessionState};
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_identity_protocol::{
    OrganizationId, RegisterFleetSession, RegisterMode, RegisterSessionRefusal,
};
use fleet_lent_transaction::OrganizationTransaction;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::SessionApprovalId;
use workspace_model::workspace_membership::{JoinRequestState, WorkspacePermission};

/// How a register uses its admission approval.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AdmissionApprovalUse {
    /// An initial register: the approval is used once, by the register that
    /// writes the session.
    Consume,
    /// A crash-recovery register (D95) of the session this approval already
    /// created, whose secret the Mac never saved: the approval stays used and
    /// only the never-confirmed secret may rotate.
    Recover,
}

/// An admission approval that may create (or recover) this session, and who
/// approved it.
pub(super) struct UsableAdmissionApproval {
    pub(super) approval: StoredAdmissionApproval,
    pub(super) approver: workspace_ids::PersonId,
    pub(super) usage: AdmissionApprovalUse,
}

impl<Transaction: OrganizationTransaction> SessionService<'_, Transaction>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<String>: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<i64>: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    /// Check the approval and its approver; reads only.
    pub(super) async fn usable_admission_approval(
        &mut self,
        organization_id: &OrganizationId,
        caller: &SessionLookupScope,
        request: &RegisterFleetSession,
        approval_id: &SessionApprovalId,
        now: EngineTime,
    ) -> Result<Result<UsableAdmissionApproval, RegisterSessionRefusal>, StoreFailure> {
        let not_usable = || Ok(Err(RegisterSessionRefusal::AdmissionApprovalNotUsable {}));
        let Some(approval) = self.repository.admission_approval(approval_id).await? else {
            return not_usable();
        };
        let Some(approver) = approval.decided_by.clone() else {
            return not_usable();
        };
        // An initial register uses an unused approval inside its window. A
        // crash recovery (D95) names the approval its session was created
        // with, already used; the approval is never used a second time.
        let usage = match (&request.mode, approval.detail.consumed_at) {
            (RegisterMode::Initial {}, None)
                if approval.decided_at.is_some_and(|decision| {
                    now < workspace_model::workspace_membership::approved_usable_until(
                        approval.expires_at,
                        decision,
                    )
                }) =>
            {
                AdmissionApprovalUse::Consume
            }
            (RegisterMode::CrashRecovery {}, Some(_)) => AdmissionApprovalUse::Recover,
            (
                RegisterMode::Initial {}
                | RegisterMode::CrashRecovery {}
                | RegisterMode::Ephemeral { .. },
                _,
            ) => {
                return not_usable();
            }
        };
        if approval.state != JoinRequestState::Approved
            || request.workspace_id.as_ref() != Some(&approval.workspace_id)
            || !approval.detail.admits(
                &caller.machine_id,
                &caller.enrollment_id,
                &request.agent_session_id,
                &request.agent_program,
            )
        {
            return not_usable();
        }
        // The approver must still hold the dual gate: this Mac's enrolled
        // owner, active in Sign-in, and an active `UseMachines` member.
        let owner = self
            .repository
            .enrolled_machine_owner(&caller.machine_id, &caller.enrollment_id)
            .await?;
        let member = self
            .repository
            .active_membership(&approval.workspace_id, &approver)
            .await?
            .is_some_and(|membership| {
                membership
                    .role
                    .permissions()
                    .contains(WorkspacePermission::UseMachines)
            });
        // Both stand active at exactly the Sign-in revisions the approval
        // pinned when it was raised; any move since fails closed.
        let standing = self
            .repository
            .active_standing_revisions(organization_id, &approver)
            .await?;
        if owner.as_ref() != Some(&approver)
            || !member
            || standing != Some(approval.pinned_revisions)
        {
            return Ok(Err(RegisterSessionRefusal::CreatorNotAllowed {}));
        }
        // A recovery only re-issues the secret of the very session this
        // approval created, while that secret was never confirmed: a live,
        // unconfirmed session at this address that the approver created in
        // the approved workspace. Anything else, including no session at all,
        // is not this approval's to touch.
        if usage == AdmissionApprovalUse::Recover
            && !matches!(
                self.repository
                    .by_claimed_address(&caller.machine_id, &request.agent_session_id)
                    .await?,
                SessionState::Active(session)
                    if session.binding == SecretBindingState::Unconfirmed
                        && session.launch.workspace_id == approval.workspace_id
                        && session.launch.creator == RecordedSessionCreator::Person(approver.clone())
            )
        {
            return not_usable();
        }
        Ok(Ok(UsableAdmissionApproval {
            approval,
            approver,
            usage,
        }))
    }

    /// Mark the approval used by the register that just wrote its session.
    pub(super) async fn consume_admission_approval(
        &mut self,
        usable: &UsableAdmissionApproval,
        event_id: &str,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        self.repository
            .consume_admission_approval(&usable.approval, event_id, now)
            .await
    }
}
