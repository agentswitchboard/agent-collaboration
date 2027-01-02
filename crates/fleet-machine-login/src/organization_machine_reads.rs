//! One page of the organization's enrolled machines with their allowed workspaces.
//!
//! A page is two reads whatever its size: the machines, then every active
//! allowance of those machines in one batch.
use crate::{
    enrollment_row_codec::{StoredMachinePageRow, StoredPageAllowanceRow},
    enrollment_row_values as values,
    policy::MachineState,
};
use central_storage::{SafeInteger, SqlValue, Statement, StoreFailure};
use fleet_identity_protocol::EnrollmentId;
use fleet_runtime_ports::{
    CentralStore, guarded_statements::text, workspace_decode_error::corrupt,
};
use message_board::{MachineLabel, WorkspaceId};
use std::{collections::BTreeMap, num::NonZeroU64};
use workspace_ids::MachineId;

/// Which machines a page lists.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MachineListFilter {
    Active,
    Revoked,
    All,
}

impl MachineListFilter {
    const fn stored(self) -> &'static str {
        match self {
            Self::Active => "enrolled",
            Self::Revoked => "revoked",
            Self::All => "all",
        }
    }
}

/// Which workspaces' machines and allowances a page shows
/// (`data-and-access-spec` DA-R1).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MachineWorkspaceScope {
    /// Every machine and every active allowance.
    Every,
    /// Only machines with an active allowance in one of these workspaces, and
    /// only those allowances. An empty set shows nothing.
    Joined(Vec<WorkspaceId>),
}

/// A machine that has completed at least one enrollment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrganizationMachineRecord {
    pub machine_id: MachineId,
    /// The current enrollment, or the last one that enrolled for a revoked machine.
    pub enrollment_id: EnrollmentId,
    pub generation: NonZeroU64,
    pub label: MachineLabel,
    pub state: MachineState,
    /// Only the active allowances, ordered by workspace id.
    pub allowed_workspaces: Vec<MachineWorkspaceAllowanceRecord>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MachineWorkspaceAllowanceRecord {
    pub workspace_id: WorkspaceId,
    /// The directory name, absent when no directory row names the workspace.
    pub workspace_name: Option<String>,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrganizationMachineRecordPage {
    pub skipped: fleet_runtime_ports::SkippedStoredRows,
    pub machines: Vec<OrganizationMachineRecord>,
    /// The cursor for the next page, when more machines follow.
    pub next: Option<MachineId>,
}

/// Reads up to `limit` machines after `after` in machine id order, within `scope`.
pub async fn read_organization_machine_page(
    host: &impl CentralStore,
    after: Option<&MachineId>,
    limit: u16,
    filter: MachineListFilter,
    scope: &MachineWorkspaceScope,
) -> Result<OrganizationMachineRecordPage, StoreFailure> {
    let cursor = after.map_or("", MachineId::as_str);
    let fetched = i64::from(limit) + 1;
    let fetched_value = SqlValue::Integer(
        SafeInteger::new(fetched).map_err(|_| corrupt("login_machines.page_limit"))?,
    );
    let statement = match scope {
        MachineWorkspaceScope::Every => {
            #[cfg(all(test, not(target_arch = "wasm32")))]
            let _ = sqlx::query_file_as!(
                StoredMachinePageRow,
                "src/queries/read_organization_machine_page.sql",
                filter.stored(),
                cursor,
                fetched,
            );
            Statement {
                sql: include_str!("queries/read_organization_machine_page.sql"),
                args: vec![text(filter.stored()), text(cursor), fetched_value],
            }
        }
        MachineWorkspaceScope::Joined(workspaces) => {
            let workspaces = workspace_set(workspaces)?;
            #[cfg(all(test, not(target_arch = "wasm32")))]
            let _ = sqlx::query_file_as!(
                StoredMachinePageRow,
                "src/queries/read_joined_organization_machine_page.sql",
                filter.stored(),
                cursor,
                fetched,
                workspaces,
            );
            Statement {
                sql: include_str!("queries/read_joined_organization_machine_page.sql"),
                args: vec![
                    text(filter.stored()),
                    text(cursor),
                    fetched_value,
                    text(&workspaces),
                ],
            }
        }
    };
    let rows = host.read(statement).await?;
    let mut skipped = fleet_runtime_ports::SkippedStoredRows::default();
    let mut machines = skipped.display_rows(&rows, "machine_id", |row| {
        decode_machine(StoredMachinePageRow::from_store(&rows, row)?)
    })?;
    let next = if machines.len() > usize::from(limit) {
        machines.truncate(usize::from(limit));
        machines.last().map(|machine| machine.machine_id.clone())
    } else {
        None
    };
    attach_allowances(host, &mut machines, scope).await?;
    Ok(OrganizationMachineRecordPage {
        machines,
        next,
        skipped,
    })
}

/// A workspace set as the JSON array the scoped queries read with `json_each`.
fn workspace_set(workspaces: &[WorkspaceId]) -> Result<String, StoreFailure> {
    let ids: Vec<&str> = workspaces.iter().map(WorkspaceId::as_str).collect();
    serde_json::to_string(&ids).map_err(|_| corrupt("login_machine_allowances.workspace_id"))
}

async fn attach_allowances(
    host: &impl CentralStore,
    machines: &mut [OrganizationMachineRecord],
    scope: &MachineWorkspaceScope,
) -> Result<(), StoreFailure> {
    if machines.is_empty() {
        return Ok(());
    }
    let ids: Vec<&str> = machines
        .iter()
        .map(|machine| machine.machine_id.as_str())
        .collect();
    let ids = serde_json::to_string(&ids).map_err(|_| corrupt("login_machines.machine_id"))?;
    let statement = match scope {
        MachineWorkspaceScope::Every => {
            #[cfg(all(test, not(target_arch = "wasm32")))]
            let _ = sqlx::query_file_as!(
                StoredPageAllowanceRow,
                "src/queries/read_machine_page_allowances.sql",
                ids,
            );
            Statement {
                sql: include_str!("queries/read_machine_page_allowances.sql"),
                args: vec![text(&ids)],
            }
        }
        MachineWorkspaceScope::Joined(workspaces) => {
            let workspaces = workspace_set(workspaces)?;
            #[cfg(all(test, not(target_arch = "wasm32")))]
            let _ = sqlx::query_file_as!(
                StoredPageAllowanceRow,
                "src/queries/read_joined_machine_page_allowances.sql",
                ids,
                workspaces,
            );
            Statement {
                sql: include_str!("queries/read_joined_machine_page_allowances.sql"),
                args: vec![text(&ids), text(&workspaces)],
            }
        }
    };
    let rows = host.read(statement).await?;
    let mut by_machine: BTreeMap<String, Vec<MachineWorkspaceAllowanceRecord>> = BTreeMap::new();
    for row in &rows.rows {
        let stored = StoredPageAllowanceRow::from_store(&rows, row)?;
        let allowance = MachineWorkspaceAllowanceRecord {
            workspace_id: values::identifier(
                &stored.workspace_id,
                "login_machine_allowances.workspace_id",
            )?,
            workspace_name: stored.workspace_name,
            updated_at_ms: values::millis(
                &stored.updated_at,
                "login_machine_allowances.updated_at",
            )?,
        };
        by_machine
            .entry(stored.machine_id)
            .or_default()
            .push(allowance);
    }
    for machine in machines.iter_mut() {
        machine.allowed_workspaces = by_machine
            .remove(machine.machine_id.as_str())
            .unwrap_or_default();
    }
    Ok(())
}

fn decode_machine(stored: StoredMachinePageRow) -> Result<OrganizationMachineRecord, StoreFailure> {
    let machine_id = stored
        .machine_id
        .ok_or_else(|| corrupt("login_machines.machine_id"))?
        .parse()
        .map_err(|_| corrupt("login_machines.machine_id"))?;
    let label = MachineLabel::try_from(stored.label.clone())
        .ok()
        .filter(|label| label.as_str() == stored.label && !stored.label.is_empty())
        .ok_or_else(|| corrupt("login_machines.label"))?;
    let state = match stored.state.as_str() {
        "enrolled" => MachineState::Enrolled,
        "revoked" => MachineState::Revoked,
        _ => return Err(corrupt("login_machines.state")),
    };
    let generation = u64::try_from(stored.enrollment_generation)
        .ok()
        .and_then(NonZeroU64::new)
        .ok_or_else(|| corrupt("login_machines.enrollment_generation"))?;
    let enrollment_id = stored
        .enrollment_id
        .ok_or_else(|| corrupt("login_machine_approvals.enrollment_id"))?;
    let created_at_ms = values::millis(&stored.created_at, "login_machines.created_at")?;
    let updated_at_ms = values::millis(&stored.updated_at, "login_machines.updated_at")?;
    if updated_at_ms < created_at_ms {
        return Err(corrupt("login_machines.updated_at"));
    }
    Ok(OrganizationMachineRecord {
        machine_id,
        enrollment_id: values::identifier(&enrollment_id, "login_machine_approvals.approval_id")?,
        generation,
        label,
        state,
        allowed_workspaces: Vec::new(),
        created_at_ms,
        updated_at_ms,
    })
}

#[cfg(test)]
#[path = "organization_machine_reads_test.rs"]
mod tests;

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "organization_machine_reads_store_test.rs"]
mod store_tests;
