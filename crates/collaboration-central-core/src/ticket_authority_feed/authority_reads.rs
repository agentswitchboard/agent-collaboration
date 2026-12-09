//! Reads of the owning store a ticket authority session and ticket issuance need. Every row is
//! decoded strictly; a value outside its closed set fails as corrupt.

use central_storage::{ReadOutcome, SqlValue, Statement, StoreFailure};
use fleet_runtime_ports::{
    CentralStore,
    guarded_statements::text,
    stored_values::{column, string},
    workspace_decode_error::corrupt,
};
use fleet_signin::revocation_log::{
    AllowanceAuthorityChange, AllowanceAuthorityState, CentralRevocationEvent,
    MembershipAuthorityChange,
};
use workspace_ids::{MachineId, PersonId, WorkspaceId};
use workspace_model::workspace_membership::{MembershipState, WorkspaceRole};

/// One committed feed row.
pub(crate) struct LoggedChange {
    pub seq: u64,
    pub event: CentralRevocationEvent,
}

fn integer(outcome: &ReadOutcome, row: &[SqlValue], name: &str) -> Result<i64, StoreFailure> {
    match column(outcome, row, name)? {
        SqlValue::Integer(value) => Ok(value.get()),
        SqlValue::Null | SqlValue::Text(_) | SqlValue::Blob(_) => Err(corrupt(name)),
    }
}

fn unsigned(outcome: &ReadOutcome, row: &[SqlValue], name: &str) -> Result<u64, StoreFailure> {
    u64::try_from(integer(outcome, row, name)?).map_err(|_| corrupt(name))
}

fn parsed<T: std::str::FromStr>(
    outcome: &ReadOutcome,
    row: &[SqlValue],
    name: &str,
) -> Result<T, StoreFailure> {
    string(outcome, row, name)?
        .parse()
        .map_err(|_| corrupt(name))
}

/// The feed's durable high-water mark: the position of its last committed row.
pub(crate) async fn read_durable_cut(host: &impl CentralStore) -> Result<u64, StoreFailure> {
    let outcome = host
        .read(Statement {
            sql: "SELECT COALESCE(MAX(seq), 0) AS cut FROM central_revocation_log",
            args: Vec::new(),
        })
        .await?;
    let row = outcome.rows.first().ok_or_else(|| corrupt("cut"))?;
    unsigned(&outcome, row, "cut")
}

/// Every committed row after `after`, through `through`, in feed order.
pub(crate) async fn read_logged_changes(
    host: &impl CentralStore,
    after: u64,
    through: u64,
) -> Result<Vec<LoggedChange>, StoreFailure> {
    let bound = |value: u64| {
        i64::try_from(value)
            .ok()
            .and_then(|value| central_storage::SafeInteger::new(value).ok())
            .map(SqlValue::Integer)
            .ok_or_else(|| corrupt("central_revocation_log.seq"))
    };
    let outcome = host
        .read(Statement {
            sql: "SELECT seq, event_kind, payload_json FROM central_revocation_log WHERE seq > ? AND seq <= ? ORDER BY seq",
            args: vec![bound(after)?, bound(through)?],
        })
        .await?;
    outcome
        .rows
        .iter()
        .map(|row| {
            Ok(LoggedChange {
                seq: unsigned(&outcome, row, "seq")?,
                event: CentralRevocationEvent::decode_stored(
                    string(&outcome, row, "event_kind")?,
                    string(&outcome, row, "payload_json")?,
                )?,
            })
        })
        .collect()
}

fn membership_rows(outcome: &ReadOutcome) -> Result<Vec<MembershipAuthorityChange>, StoreFailure> {
    outcome
        .rows
        .iter()
        .map(|row| {
            Ok(MembershipAuthorityChange {
                workspace_id: parsed(outcome, row, "workspace_id")?,
                person_id: parsed(outcome, row, "person_id")?,
                workspace_auth_epoch: unsigned(outcome, row, "workspace_auth_epoch")?,
                state: MembershipState::from_stored(string(outcome, row, "state")?)
                    .map_err(|_| corrupt("workspace_members.state"))?,
                role: WorkspaceRole::from_stored(string(outcome, row, "role")?)
                    .map_err(|_| corrupt("workspace_members.role"))?,
            })
        })
        .collect()
}

/// Every membership row of `person`, in workspace order.
pub(crate) async fn read_person_authority(
    host: &impl CentralStore,
    person: &PersonId,
) -> Result<Vec<MembershipAuthorityChange>, StoreFailure> {
    let outcome = host
        .read(Statement {
            sql: "SELECT workspace_id, person_id, workspace_auth_epoch, state, role FROM workspace_members WHERE person_id = ? ORDER BY workspace_id",
            args: vec![text(person)],
        })
        .await?;
    membership_rows(&outcome)
}

/// Every membership row of `workspace`, in person order.
pub(crate) async fn read_workspace_authority(
    host: &impl CentralStore,
    workspace: &WorkspaceId,
) -> Result<Vec<MembershipAuthorityChange>, StoreFailure> {
    let outcome = host
        .read(Statement {
            sql: "SELECT workspace_id, person_id, workspace_auth_epoch, state, role FROM workspace_members WHERE workspace_id = ? ORDER BY person_id",
            args: vec![text(workspace)],
        })
        .await?;
    membership_rows(&outcome)
}

/// Every allowance row of `machine`, active or withdrawn, in workspace order.
pub(crate) async fn read_machine_allowances(
    host: &impl CentralStore,
    machine: &MachineId,
) -> Result<Vec<AllowanceAuthorityChange>, StoreFailure> {
    let outcome = host
        .read(Statement {
            sql: "SELECT machine_id, workspace_id, allowance_generation, state FROM login_machine_allowances WHERE machine_id = ? ORDER BY workspace_id",
            args: vec![text(machine)],
        })
        .await?;
    outcome
        .rows
        .iter()
        .map(|row| {
            Ok(AllowanceAuthorityChange {
                machine_id: parsed(&outcome, row, "machine_id")?,
                workspace_id: parsed(&outcome, row, "workspace_id")?,
                allowance_generation: unsigned(&outcome, row, "allowance_generation")?,
                state: match string(&outcome, row, "state")? {
                    "active" => AllowanceAuthorityState::Active,
                    "withdrawn" => AllowanceAuthorityState::Withdrawn,
                    _ => return Err(corrupt("login_machine_allowances.state")),
                },
            })
        })
        .collect()
}
