//! Private fixture IPC: one read-only snapshot of the modern org-owned sign-in rows.
//! The raw compact statement is returned only to the fixture caller; never log it.
use crate::{
    identity_contract::{FenceRevision, OrganizationFenceState, PersonFenceState},
    person_request::AdminOperationId,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use central_storage::{ReadOutcome, SafeInteger, Statement, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::CentralStore;
use fleet_runtime_ports::{
    stored_values::{json, string},
    workspace_decode_error::corrupt,
};
use fleet_signin::organization_change::{
    ChangeRequestId, MachineAllowanceState, OrganizationChangeKind,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use uuid::Uuid;
use workspace_model::{PersonId, RequestId, ResourceName, Timestamp, WorkspaceId, WorkspaceState};

mod machines;
pub use machines::{
    ObservedApprovalEndReason, ObservedApprovalState, ObservedMachine, ObservedMachineApproval,
    ObservedMachineState,
};

/// Canonical empty fixture shared with launcher apparatus under test-support.
pub const EMPTY_SIGNIN_OBSERVATION_JSON: &str = include_str!("signin_observation_empty.json");

/// The agreed minimal sign-in facts from the owning modern store.
/// Deliberately has no Debug: `statement` belongs only in the private IPC answer.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignInObservation {
    pub statement: Option<String>,
    pub stamp: Option<ObservedStamp>,
    pub records: Vec<ObservedChangeRecord>,
    pub organization_floor: Option<ObservedOrganizationFloor>,
    pub person_floors: Vec<ObservedPersonFloor>,
    pub used_requests: Vec<ObservedUsedRequest>,
    pub workspaces: Vec<ObservedWorkspace>,
    pub machines: Vec<ObservedMachine>,
    pub machine_approvals: Vec<ObservedMachineApproval>,
    pub complete: bool,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedStamp {
    pub digest: String,
    pub key_id: Option<String>,
    pub expires_at: Option<i64>,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedOrganizationFloor {
    pub revision: FenceRevision,
    pub state: OrganizationFenceState,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedPersonFloor {
    pub subject_id: PersonId,
    pub person_id: PersonId,
    pub revision: FenceRevision,
    pub state: PersonFenceState,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedUsedRequest {
    pub id: RequestId,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedWorkspace {
    pub workspace_id: WorkspaceId,
    pub name: ResourceName,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedChangeRecord {
    pub kind: ObservedChangeKind,
    pub request_id: ChangeRequestId,
    pub target_id: String,
    pub created_at_millis: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowance_state: Option<MachineAllowanceState>,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ObservedChangeKind {
    Targeted(OrganizationChangeKind),
    Allowance(MachineAllowanceRecordKind),
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MachineAllowanceRecordKind {
    MachineAllowanceChanged,
}

impl SignInObservation {
    /// Used without touching storage when the host has never opened this org.
    #[must_use]
    pub fn nothing_stored() -> Self {
        Self {
            statement: None,
            stamp: None,
            records: vec![],
            organization_floor: None,
            person_floors: vec![],
            used_requests: vec![],
            workspaces: vec![],
            machines: vec![],
            machine_approvals: vec![],
            complete: true,
        }
    }
}

// One SQLite statement supplies one snapshot. Do not page, cap, or open another
// store here: every row in the already-addressed owning store must be observed.
// workerd intentionally caps SQLITE_LIMIT_COMPOUND_SELECT at five terms
// (cloudflare/workerd src/workerd/util/sqlite.c++, setupSecurity). Each CTE stays below it;
// the outer three-term SELECT preserves per-row results without a large JSON aggregate.
// The CAST keeps the generated JSON payload typed TEXT in the CTE result.
const SNAPSHOT: &str = r#"
WITH identity_records_and_organization_floor AS (
SELECT 0 AS row_group,id AS row_id,json_object('kind','identity','row',json_object(
 'id',id,'statement',organization_statement,'created_at',created_at,'updated_at',updated_at)) AS payload
 FROM signin_organization_identity
UNION ALL SELECT 1,id,json_object('kind','record','row',json_object(
 'id',id,'request_id',request_id,'kind',kind,'origin',origin,'actor_person_id',actor_person_id,
 'permission_checked',permission_checked,'target_id',target_id,'created_at',created_at,'updated_at',updated_at,
 'workspace_id',workspace_id,'allowance_state',allowance_state))
 FROM signin_change_records
UNION ALL SELECT 2,id,json_object('kind','organizationFloor','row',json_object(
 'id',id,'minimum_revision',minimum_revision,'state',state,'policy_digest',permission_policy_digest,
 'reject_through_ms',request_reject_through_ms,'created_at',created_at,'updated_at',updated_at))
 FROM signin_authorization_floors
), person_proofs_and_workspaces AS (
SELECT 3 AS row_group,person_id AS row_id,json_object('kind','personFloor','row',json_object(
 'id',id,'organization_id',organization_id,'person_id',person_id,'minimum_revision',minimum_revision,
 'state',state,'created_at',created_at,'updated_at',updated_at)) AS payload
 FROM signin_person_authorization_floors
UNION ALL SELECT 4,id,json_object('kind','usedRequest','row',json_object(
 'id',id,'organization_id',organization_id,'request_time_ms',request_time_ms,'operation_id',operation_id,
 'person_id',actor_person_id,'session_id',actor_session_id,'intent_digest',intent_digest,
 'proof_key_thumbprint',proof_key_thumbprint,'created_at',created_at,'updated_at',updated_at))
 FROM admin_used_requests
UNION ALL SELECT 5,workspace_id,json_object('kind','workspace','row',json_object(
 'workspaceId',workspace_id,'name',name,'state',state,'createdAt',created_at,'updatedAt',updated_at))
 FROM directory_workspaces
), machines_and_approvals AS (
SELECT 6 AS row_group,machine_id AS row_id,json_object('kind','machine','row',json_object(
 'machine_id',machine_id,'label',label,'state',state,
 'active_workspaces','' || (SELECT json_group_array(workspace_id) FROM (
    SELECT workspace_id FROM login_machine_allowances
    WHERE machine_id=login_machines.machine_id AND state='active' ORDER BY allowance_id
  )),'enrollment_generation',enrollment_generation,
 'created_at',created_at,'updated_at',updated_at)) AS payload
 FROM login_machines
UNION ALL SELECT 7,a.approval_id,json_object('kind','machineApproval','row',json_object(
 'approval_id',a.approval_id,'request_id',a.request_id,'label',a.label,
 'allowed_workspaces',a.allowed_workspaces,'state',a.state,'end_reason',a.end_reason,
 'approved_by_person_id',a.approved_by_person_id,'permission_checked',a.permission_checked,
 'base_generation',a.base_generation,'code_expires_at',a.code_expires_at,
 'machine_client_id',a.machine_client_id,'last_grant_at',a.last_grant_at,'ended_at',a.ended_at,
 'created_at',a.created_at,'updated_at',a.updated_at,'machine_id',m.machine_id))
 FROM login_machine_approvals a LEFT JOIN login_machines m ON m.machine_id=a.machine_id
)
SELECT row_group,row_id,CAST(payload AS TEXT) AS payload FROM identity_records_and_organization_floor
UNION ALL SELECT row_group,row_id,CAST(payload AS TEXT) AS payload FROM person_proofs_and_workspaces
UNION ALL SELECT row_group,row_id,CAST(payload AS TEXT) AS payload FROM machines_and_approvals
ORDER BY row_group,row_id
"#;

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    content = "row",
    rename_all = "camelCase",
    deny_unknown_fields
)]
enum SnapshotRow {
    Identity(IdentityRow),
    Record(ChangeRow),
    OrganizationFloor(OrganizationFloorRow),
    PersonFloor(PersonFloorRow),
    UsedRequest(UsedRequestRow),
    Workspace(WorkspaceRow),
    Machine(machines::StoredMachineRow),
    MachineApproval(machines::StoredMachineRow),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdentityRow {
    id: OrganizationId,
    statement: String,
    created_at: SafeInteger,
    updated_at: SafeInteger,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum StoredChangeOrigin {
    SignInProvisioning,
    Person,
    Automatic,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeRow {
    id: String,
    request_id: ChangeRequestId,
    kind: ObservedChangeKind,
    origin: StoredChangeOrigin,
    actor_person_id: Option<String>,
    permission_checked: Option<String>,
    target_id: String,
    created_at: SafeInteger,
    updated_at: SafeInteger,
    workspace_id: Option<WorkspaceId>,
    allowance_state: Option<MachineAllowanceState>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrganizationFloorRow {
    id: OrganizationId,
    minimum_revision: FenceRevision,
    state: OrganizationFenceState,
    policy_digest: String,
    reject_through_ms: SafeInteger,
    created_at: SafeInteger,
    updated_at: SafeInteger,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PersonFloorRow {
    id: PersonId,
    organization_id: OrganizationId,
    person_id: PersonId,
    minimum_revision: FenceRevision,
    state: PersonFenceState,
    created_at: SafeInteger,
    updated_at: SafeInteger,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UsedRequestRow {
    id: RequestId,
    organization_id: OrganizationId,
    request_time_ms: SafeInteger,
    operation_id: Option<AdminOperationId>,
    person_id: PersonId,
    session_id: String,
    intent_digest: String,
    proof_key_thumbprint: String,
    created_at: SafeInteger,
    updated_at: SafeInteger,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorkspaceRow {
    workspace_id: WorkspaceId,
    name: String,
    state: WorkspaceState,
    created_at: Timestamp,
    updated_at: Timestamp,
}

fn non_empty(value: &str, field: &str) -> Result<(), StoreFailure> {
    if value.is_empty() {
        return Err(corrupt(field));
    }
    Ok(())
}
fn canonical_v7(value: &str, field: &str) -> Result<Uuid, StoreFailure> {
    let id = Uuid::parse_str(value).map_err(|_| corrupt(field))?;
    if !fleet_runtime_ports::uuid_v7(id) || id.to_string() != value {
        return Err(corrupt(field));
    }
    Ok(id)
}
fn check_times(created: SafeInteger, updated: SafeInteger) -> Result<(), StoreFailure> {
    for value in [created, updated] {
        Timestamp::from_timestamp_millis(value.get())
            .ok_or_else(|| corrupt("signin_observation.timestamp"))?;
    }
    Ok(())
}

/// Partial facts from stored bytes, deliberately not a signature/profile check.
fn stamp_facts(statement: &str) -> ObservedStamp {
    let part = |index| -> Option<serde_json::Value> {
        let encoded = statement.split('.').nth(index)?;
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(encoded).ok()?).ok()
    };
    let header = part(0);
    let claims = part(1);
    ObservedStamp {
        digest: format!("{:x}", Sha512::digest(statement.as_bytes())),
        key_id: header
            .as_ref()
            .and_then(|value| value.get("kid")?.as_str().map(str::to_owned)),
        expires_at: claims.as_ref().and_then(|value| value.get("exp")?.as_i64()),
    }
}

fn decode_snapshot(
    rows: &ReadOutcome,
    organization: &OrganizationId,
) -> Result<SignInObservation, StoreFailure> {
    let mut observation = SignInObservation::nothing_stored();
    let mut machine_approvals = Vec::new();
    for row in &rows.rows {
        let row: SnapshotRow = json(string(rows, row, "payload")?, "signin_observation.snapshot")?;
        match row {
            SnapshotRow::Identity(row) => {
                if observation.statement.is_some() || row.id != *organization {
                    return Err(corrupt("signin_organization_identity.id"));
                }
                non_empty(
                    &row.statement,
                    "signin_organization_identity.organization_statement",
                )?;
                check_times(row.created_at, row.updated_at)?;
                observation.stamp = Some(stamp_facts(&row.statement));
                observation.statement = Some(row.statement);
            }
            SnapshotRow::Record(row) => {
                check_times(row.created_at, row.updated_at)?;
                if matches!(row.origin, StoredChangeOrigin::SignInProvisioning)
                    && row.kind
                        == ObservedChangeKind::Targeted(OrganizationChangeKind::StampRenewed)
                {
                    fleet_contracts::OrganizationStatementDigest::try_from(
                        row.request_id.as_str().to_owned(),
                    )
                    .map_err(|_| corrupt("signin_change_records.request_id"))?;
                }
                match (row.origin, row.actor_person_id, row.permission_checked) {
                    (
                        StoredChangeOrigin::SignInProvisioning | StoredChangeOrigin::Automatic,
                        None,
                        None,
                    ) => {}
                    (StoredChangeOrigin::Person, Some(person_id), Some(permission_checked)) => {
                        non_empty(&person_id, "signin_change_records.actor_person_id")?;
                        non_empty(
                            &permission_checked,
                            "signin_change_records.permission_checked",
                        )?;
                    }
                    _ => return Err(corrupt("signin_change_records.origin")),
                };
                non_empty(&row.target_id, "signin_change_records.target_id")?;
                canonical_v7(&row.id, "signin_change_records.id")?;
                match (row.kind, &row.workspace_id, row.allowance_state) {
                    (ObservedChangeKind::Targeted(_), None, None) => {}
                    (ObservedChangeKind::Allowance(_), Some(_), Some(_)) => {
                        let _: workspace_ids::MachineId = row
                            .target_id
                            .parse()
                            .map_err(|_| corrupt("signin_change_records.target_id"))?;
                    }
                    _ => return Err(corrupt("signin_change_records.allowance_state")),
                }
                observation.records.push(ObservedChangeRecord {
                    request_id: row.request_id,
                    kind: row.kind,
                    target_id: row.target_id,
                    created_at_millis: row.created_at.get(),
                    workspace_id: row.workspace_id,
                    allowance_state: row.allowance_state,
                });
            }
            SnapshotRow::OrganizationFloor(row) => {
                if observation.organization_floor.is_some() || row.id != *organization {
                    return Err(corrupt("signin_authorization_floors.id"));
                }
                fleet_contracts::PermissionPolicyDigest::try_from(row.policy_digest)
                    .map_err(|_| corrupt("signin_authorization_floors.permission_policy_digest"))?;
                if row.reject_through_ms.get() < 0 {
                    return Err(corrupt(
                        "signin_authorization_floors.request_reject_through_ms",
                    ));
                }
                check_times(row.created_at, row.updated_at)?;
                observation.organization_floor = Some(ObservedOrganizationFloor {
                    revision: row.minimum_revision,
                    state: row.state,
                });
            }
            SnapshotRow::PersonFloor(row) => {
                if row.organization_id != *organization {
                    return Err(corrupt(
                        "signin_person_authorization_floors.organization_id",
                    ));
                }
                check_times(row.created_at, row.updated_at)?;
                observation.person_floors.push(ObservedPersonFloor {
                    subject_id: row.id,
                    person_id: row.person_id,
                    revision: row.minimum_revision,
                    state: row.state,
                });
            }
            SnapshotRow::UsedRequest(row) => {
                if row.organization_id != *organization {
                    return Err(corrupt("admin_used_requests.organization_id"));
                }
                if row.request_time_ms.get() < 0 {
                    return Err(corrupt("admin_used_requests.request_time_ms"));
                }
                canonical_v7(&row.session_id, "admin_used_requests.actor_session_id")?;
                non_empty(&row.intent_digest, "admin_used_requests.intent_digest")?;
                non_empty(
                    &row.proof_key_thumbprint,
                    "admin_used_requests.proof_key_thumbprint",
                )?;
                check_times(row.created_at, row.updated_at)?;
                let _validated_marker = (row.operation_id, row.person_id);
                observation
                    .used_requests
                    .push(ObservedUsedRequest { id: row.id });
            }
            SnapshotRow::Workspace(row) => {
                let name = ResourceName::try_from(row.name.clone())
                    .map_err(|_| corrupt("directory_workspaces.name"))?;
                // ResourceName trims incoming input. A stored row must already
                // be canonical; observation must never rewrite its name.
                if name.as_str() != row.name {
                    return Err(corrupt("directory_workspaces.name"));
                }
                observation.workspaces.push(ObservedWorkspace {
                    workspace_id: row.workspace_id,
                    name,
                });
                let _validated_directory = (row.state, row.created_at, row.updated_at);
            }
            SnapshotRow::Machine(row) => observation
                .machines
                .push(machines::decode_machine_observation(row)?),
            SnapshotRow::MachineApproval(row) => {
                machine_approvals.push(machines::decode_approval_observation(row)?)
            }
        }
    }
    machine_approvals.sort_unstable_by(|(left_time, left), (right_time, right)| {
        left_time
            .cmp(right_time)
            .then_with(|| left.approval_id.as_str().cmp(right.approval_id.as_str()))
    });
    observation.machine_approvals = machine_approvals
        .into_iter()
        .map(|(_, approval)| approval)
        .collect();
    Ok(observation)
}

/// Observes an already-opened, already-migrated owning store. Unknown-org handling
/// belongs to the host, which returns `nothing_stored()` without opening storage.
pub async fn observe_signin_organization(
    host: &impl CentralStore,
    organization: &OrganizationId,
) -> Result<SignInObservation, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: SNAPSHOT,
            args: vec![],
        })
        .await?;
    decode_snapshot(&rows, organization)
}

#[cfg(test)]
#[path = "signin_test_observation_test.rs"]
mod tests;
