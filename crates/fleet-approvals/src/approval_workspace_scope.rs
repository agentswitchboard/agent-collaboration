//! The workspaces whose live provider approvals one signed-in person may read and decide.
//!
//! A person reaches an approval only through an active membership whose role grants
//! `ApproveToolCalls` (`initiative/D123`) in the workspace the approval was raised in. The
//! membership rows are read inside the approval's own organization transaction, so a removal
//! that commits first hides the request from every later read, decide and replay.

use central_storage::{SqlValue, StoreFailure};
#[cfg(test)]
use fleet_engine::owner_sql::CheckedStorage;
use fleet_engine::{checked_engine_statement, checked_subject_projection};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_signin::ApprovalPersonAdmission;
use workspace_ids::{MachineId, WorkspaceId};
use workspace_model::workspace_membership::{StoredMembershipColumns, WorkspacePermission};

use crate::approval_store_transaction::ApprovalStoreTransaction;

checked_subject_projection!(StoredApprovalMembership {
    workspace_id: String,
    role: String,
    state: String,
    membership_generation: i64,
    added_via: String,
    removed_at: Option<String>,
    removed_by_person_id: Option<String>,
});

#[cfg(feature = "test-support")]
checked_subject_projection!(StoredDirectoryWorkspace {
    workspace_id: Option<String>,
});

#[cfg(test)]
type CheckedApprovalMembership = StoredApprovalMembership<CheckedStorage>;
#[cfg(all(test, feature = "test-support"))]
type CheckedDirectoryWorkspace = StoredDirectoryWorkspace<CheckedStorage>;

/// The workspaces a person may approve in, bound into the person approval reads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ApprovalWorkspaceScope {
    workspaces: Vec<WorkspaceId>,
    machine_pin: Option<MachineId>,
}

impl ApprovalWorkspaceScope {
    /// Every workspace where the admitted person holds an active membership granting
    /// `ApproveToolCalls`. Every stored membership value is decoded, so a damaged row
    /// fails as corrupt rather than silently narrowing what the person sees.
    pub(crate) async fn for_person_admission(
        transaction: &mut impl ApprovalStoreTransaction,
        admission: &ApprovalPersonAdmission,
    ) -> Result<Self, StoreFailure> {
        let statement = checked_engine_statement!(
            query_file_as,
            [CheckedApprovalMembership],
            "src/queries/read_person_approval_workspaces.sql",
            person_id = admission.person().as_str().to_owned(),
        );
        let outcome = transaction.read_approval_statement(statement).await?;
        let mut workspaces = Vec::new();
        for cells in &outcome.rows {
            let row = StoredApprovalMembership::read_named(&outcome, cells)?;
            let workspace = parse_workspace(row.workspace_id.stored_text()?)?;
            // Every validated value, before any eligibility (DA-R11).
            let membership = StoredMembershipColumns {
                role: row.role.stored_text()?,
                state: row.state.stored_text()?,
                membership_generation: match row.membership_generation.raw() {
                    SqlValue::Integer(value) => Some(value.get()),
                    SqlValue::Null | SqlValue::Text(_) | SqlValue::Blob(_) => None,
                },
                added_via: row.added_via.stored_text()?,
                removed_at: row.removed_at.stored_optional_text()?,
                removed_by_person_id: row.removed_by_person_id.stored_optional_text()?,
            }
            .decode()
            .map_err(|column| corrupt(column.stored_name()))?;
            if membership.active_role().is_some_and(|role| {
                role.permissions()
                    .contains(WorkspacePermission::ApproveToolCalls)
            }) {
                workspaces.push(workspace);
            }
        }
        Ok(Self {
            workspaces,
            machine_pin: admission.target_machine_id().cloned(),
        })
    }

    pub(crate) fn machine_pin_arg(&self) -> String {
        self.machine_pin
            .as_ref()
            .map_or("", MachineId::as_str)
            .to_owned()
    }

    pub(crate) fn permits_machine(&self, machine_id: &MachineId) -> bool {
        self.machine_pin
            .as_ref()
            .is_none_or(|pin| pin == machine_id)
    }

    /// The test-support fixture decider stands in for an approver in every workspace.
    #[cfg(feature = "test-support")]
    pub(crate) async fn every_workspace(
        transaction: &mut impl ApprovalStoreTransaction,
    ) -> Result<Self, StoreFailure> {
        let statement = checked_engine_statement!(
            query_file_as,
            [CheckedDirectoryWorkspace],
            "src/queries/read_every_approval_workspace.sql",
        );
        let outcome = transaction.read_approval_statement(statement).await?;
        let mut workspaces = Vec::with_capacity(outcome.rows.len());
        for cells in &outcome.rows {
            let row = StoredDirectoryWorkspace::read_named(&outcome, cells)?;
            let stored = row
                .workspace_id
                .stored_optional_text()?
                .ok_or_else(|| corrupt("directory_workspaces.workspace_id"))?;
            workspaces.push(parse_workspace(stored)?);
        }
        Ok(Self {
            workspaces,
            machine_pin: None,
        })
    }

    /// The scope as the JSON array the person approval reads bind.
    pub(crate) fn bound(&self) -> Result<String, StoreFailure> {
        let ids: Vec<&str> = self.workspaces.iter().map(WorkspaceId::as_str).collect();
        serde_json::to_string(&ids).map_err(|_| corrupt("workspace_members.approval_scope"))
    }
}

fn parse_workspace(stored: &str) -> Result<WorkspaceId, StoreFailure> {
    stored
        .parse()
        .map_err(|_| corrupt("workspace_members.workspace_id"))
}
