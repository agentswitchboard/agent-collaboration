//! The one way a membership write is planned (`sessions/DEL-23`, R58).
//!
//! A membership write advances the member's `workspace_auth_epoch` in its own row and appends
//! that row, as written, to `central_revocation_log`. Both statements go into the caller's one
//! batch, so the epoch and its feed row commit together or not at all. Creation, direct changes
//! (add, role change, removal, leave, owner self-join) and an approved join all come here.

use crate::WorkspaceRuntime;
use crate::workspace_governance_store::membership_store::{MemberRow, plan_member};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_runtime_ports::{CentralStore, WorkspaceStores, stored_values::format_utc_millis};
use fleet_signin::revocation_log::RevocationLogAppend;
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_rules::workspace_membership_machine::MembershipCell;

/// A planned membership write: the row it leaves and the statements, in order, that write it
/// and log it.
pub(crate) struct MemberAuthorityWrite {
    pub row: MemberRow,
    pub statements: [GuardedStatement; 2],
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Plans `next` over `existing` for `person` in `workspace`, as `actor` at `now`.
    pub(crate) fn plan_member_authority_write(
        &self,
        existing: Option<&MemberRow>,
        workspace: &WorkspaceId,
        person: &PersonId,
        next: MembershipCell,
        actor: &PersonId,
        now: Timestamp,
    ) -> Result<MemberAuthorityWrite, StoreFailure> {
        let planned = plan_member(
            existing,
            workspace,
            person,
            next,
            actor,
            self.execution.mint()?,
            now,
        )?;
        let log_id = self.execution.mint::<String>()?;
        let at = format_utc_millis(now);
        let logged = RevocationLogAppend {
            log_id: &log_id,
            at: &at,
        }
        .membership(workspace, person);
        Ok(MemberAuthorityWrite {
            row: planned.row,
            statements: [planned.statement, logged],
        })
    }
}
