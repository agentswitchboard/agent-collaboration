//! Checked SQL for using one `session_admission` approval inside the
//! registration transaction (`initiative/D119`, P1): read the approval and the
//! machine's enrolled owner, then mark the approval used and audit it. Every
//! stored value is decoded and its outcome rechecked; damage fails as corrupt.
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_identity_protocol::{EnrollmentId, OrganizationId, SessionAdmissionDetail};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use fleet_signin::person_proof::{FloorRevision, OrganizationFloorState, PersonFloorState};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, query_as::query_as, types::Type,
};
use workspace_ids::{MachineId, PersonId, SessionApprovalId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::workspace_membership::{JoinRequestResolution, JoinRequestState};

use super::{SessionRepository, require_one, store_error};
use crate::session_row::{decode_time, parse};

/// The organization and person Sign-in revisions an approval pins when it is
/// raised, decoded by Sign-in's own revision rule.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SignInRevisions {
    pub(crate) organization: FloorRevision,
    pub(crate) person: FloorRevision,
}

/// One stored `session_admission` approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StoredAdmissionApproval {
    pub(crate) approval_id: SessionApprovalId,
    pub(crate) workspace_id: WorkspaceId,
    /// The Mac owner the approval was raised for.
    pub(crate) requester: PersonId,
    /// The organization and person Sign-in revisions pinned when it was raised.
    pub(crate) pinned_revisions: SignInRevisions,
    pub(crate) state: JoinRequestState,
    /// The deciding person, set exactly when approved or declined.
    pub(crate) decided_by: Option<PersonId>,
    pub(crate) decided_at: Option<EngineTime>,
    pub(crate) expires_at: EngineTime,
    pub(crate) detail: SessionAdmissionDetail,
    /// The exact stored text, so the use can only replace what was read.
    pub(crate) stored_detail: String,
}

#[derive(sqlx::FromRow)]
pub(super) struct AdmissionApprovalRow {
    approval_id: String,
    workspace_id: String,
    // Nullable since 0033 for mcp_tool_call rows from Workspace Bots; a
    // session admission always names its requester, so NULL is corrupt.
    requester_person_id: Option<String>,
    requester_org_revision: Option<i64>,
    requester_person_revision: Option<i64>,
    state: String,
    resolution_reason: Option<String>,
    decided_by_person_id: Option<String>,
    decided_at: Option<String>,
    expires_at: String,
    detail_json: String,
    created_at: String,
    updated_at: String,
}

impl AdmissionApprovalRow {
    fn decode(self) -> Result<StoredAdmissionApproval, StoreFailure> {
        let state = JoinRequestState::from_stored(&self.state)
            .map_err(|_| corrupt("durable_action_approvals.state"))?;
        // A session approval is never superseded; only a join request is.
        // The governance reader refuses the same row.
        if state == JoinRequestState::Superseded {
            return Err(corrupt("durable_action_approvals.state"));
        }
        let resolution = self
            .resolution_reason
            .as_deref()
            .map(JoinRequestResolution::from_stored)
            .transpose()
            .map_err(|_| corrupt("durable_action_approvals.resolution_reason"))?;
        state
            .check_resolution(resolution)
            .and_then(|()| {
                state.check_decision(
                    self.decided_by_person_id.is_some(),
                    self.decided_at.is_some(),
                )
            })
            .map_err(|_| corrupt("durable_action_approvals.outcome"))?;
        // The row's own times are real timestamps, as the governance reader
        // requires of the same row; they are checked, not used, here.
        parse::<Timestamp>(&self.created_at, "durable_action_approvals.created_at")?;
        parse::<Timestamp>(&self.updated_at, "durable_action_approvals.updated_at")?;
        // The decision time is a real timestamp too.
        let decided_at = self
            .decided_at
            .as_deref()
            .map(|value| parse::<Timestamp>(value, "durable_action_approvals.decided_at"))
            .transpose()?;
        let pinned_revisions = SignInRevisions {
            organization: revision(
                self.requester_org_revision
                    .ok_or_else(|| corrupt("durable_action_approvals.requester_org_revision"))?,
                "durable_action_approvals.requester_org_revision",
            )?,
            person: revision(
                self.requester_person_revision
                    .ok_or_else(|| corrupt("durable_action_approvals.requester_person_revision"))?,
                "durable_action_approvals.requester_person_revision",
            )?,
        };
        let requester_person_id = self
            .requester_person_id
            .ok_or_else(|| corrupt("durable_action_approvals.requester_person_id"))?;
        let detail = SessionAdmissionDetail::from_stored(&self.detail_json)
            .map_err(|_| corrupt("durable_action_approvals.detail_json"))?;
        if detail.consumed_at.is_some() && state != JoinRequestState::Approved {
            return Err(corrupt("durable_action_approvals.detail_json"));
        }
        Ok(StoredAdmissionApproval {
            approval_id: parse(&self.approval_id, "durable_action_approvals.approval_id")?,
            workspace_id: parse(&self.workspace_id, "durable_action_approvals.workspace_id")?,
            requester: parse(
                &requester_person_id,
                "durable_action_approvals.requester_person_id",
            )?,
            pinned_revisions,
            state,
            decided_by: self
                .decided_by_person_id
                .as_deref()
                .map(|value| parse(value, "durable_action_approvals.decided_by_person_id"))
                .transpose()?,
            decided_at,
            expires_at: decode_time(self.expires_at)?,
            detail,
            stored_detail: self.detail_json,
        })
    }
}

#[derive(sqlx::FromRow)]
struct MachineOwnerRow {
    approved_by_person_id: String,
}

#[derive(sqlx::FromRow)]
pub(super) struct PersonStandingRow {
    org_state: String,
    org_revision: i64,
    person_state: Option<String>,
    person_revision: Option<i64>,
}

impl PersonStandingRow {
    /// The live revisions while the organization and the person both stand
    /// active; `None` when the person has no floor or either is not active.
    /// States and revisions decode by Sign-in's own floor rules, so a damaged
    /// floor fails as corrupt instead of reading as inactive.
    fn decode(self) -> Result<Option<SignInRevisions>, StoreFailure> {
        let organization = OrganizationFloorState::parse(&self.org_state)?;
        let org_revision = revision(
            self.org_revision,
            "signin_authorization_floors.minimum_revision",
        )?;
        let (person, person_revision) = match (self.person_state, self.person_revision) {
            (None, None) => return Ok(None),
            (Some(state), Some(value)) => (
                PersonFloorState::parse(&state)?,
                revision(value, "signin_person_authorization_floors.minimum_revision")?,
            ),
            _ => return Err(corrupt("signin_person_authorization_floors.state")),
        };
        Ok(
            (organization == OrganizationFloorState::Active && person == PersonFloorState::Active)
                .then_some(SignInRevisions {
                    organization: org_revision,
                    person: person_revision,
                }),
        )
    }
}

#[cfg(test)]
#[path = "session_admission_repository_test.rs"]
mod tests;

/// A stored Sign-in revision, under Sign-in's own range rule.
fn revision(value: i64, field: &'static str) -> Result<FloorRevision, StoreFailure> {
    FloorRevision::try_from(value).map_err(|_| corrupt(field))
}

macro_rules! read_admission {
    ($row:ident, $file:literal $(, $input:expr)* $(,)?) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!($row, $file $(, $input)*);
        query_as::<_, $row>(include_str!(concat!("../", $file)))$(.bind($input))*
    }};
}

macro_rules! write_admission {
    ($tx:expr, $file:literal $(, $input:expr)* $(,)?) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file!($file $(, $input)*);
        let result = query(include_str!(concat!("../", $file)))$(.bind($input))*
            .execute($tx.executor()).await.map_err(store_error)?;
        require_one::<Transaction>(result)
    }};
}

impl<Transaction: CentralTransaction> SessionRepository<'_, Transaction>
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
    /// The `session_admission` approval with this id; any other kind is absent.
    pub(crate) async fn admission_approval(
        &mut self,
        approval_id: &SessionApprovalId,
    ) -> Result<Option<StoredAdmissionApproval>, StoreFailure> {
        read_admission!(
            AdmissionApprovalRow,
            "src/queries/read_admission_approval.sql",
            approval_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(store_error)?
        .map(AdmissionApprovalRow::decode)
        .transpose()
    }

    /// The person who enrolled this machine, while that enrollment stands.
    pub(crate) async fn enrolled_machine_owner(
        &mut self,
        machine_id: &MachineId,
        enrollment_id: &EnrollmentId,
    ) -> Result<Option<PersonId>, StoreFailure> {
        read_admission!(
            MachineOwnerRow,
            "src/queries/read_enrolled_machine_owner.sql",
            enrollment_id.as_str().to_owned(),
            machine_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(store_error)?
        .map(|row| {
            parse(
                &row.approved_by_person_id,
                "login_machine_approvals.approved_by_person_id",
            )
        })
        .transpose()
    }

    /// The live organization and person Sign-in revisions, while both stand
    /// active; `None` when either is missing or not active.
    pub(crate) async fn active_standing_revisions(
        &mut self,
        organization_id: &OrganizationId,
        person_id: &PersonId,
    ) -> Result<Option<SignInRevisions>, StoreFailure> {
        let row = read_admission!(
            PersonStandingRow,
            "src/queries/read_owner_floors.sql",
            organization_id.as_str().to_owned(),
            person_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(store_error)?;
        Ok(row.map(PersonStandingRow::decode).transpose()?.flatten())
    }

    /// Mark the approval used at `now` and audit it, replacing exactly the
    /// detail that was read: a second use in any transaction changes nothing.
    pub(crate) async fn consume_admission_approval(
        &mut self,
        approval: &StoredAdmissionApproval,
        event_id: &str,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        let approver = approval
            .decided_by
            .as_ref()
            .ok_or_else(|| corrupt("durable_action_approvals.decided_by_person_id"))?;
        let used = SessionAdmissionDetail {
            consumed_at: Some(now),
            ..approval.detail.clone()
        }
        .to_stored()
        .map_err(|_| corrupt("durable_action_approvals.detail_json"))?;
        let at = format_utc_millis(now);
        write_admission!(
            self.tx,
            "src/queries/consume_admission_approval.sql",
            used,
            at.clone(),
            approval.approval_id.as_str().to_owned(),
            approval.stored_detail.clone()
        )?;
        let detail = format!(
            r#"{{"machineId":"{}","enrollmentId":"{}"}}"#,
            approval.detail.machine_id,
            approval.detail.enrollment_id.as_str()
        );
        write_admission!(
            self.tx,
            "src/queries/insert_session_approval_event.sql",
            event_id.to_owned(),
            approval.workspace_id.as_str().to_owned(),
            approver.as_str().to_owned(),
            approval.approval_id.as_str().to_owned(),
            approval.requester.as_str().to_owned(),
            detail,
            at.clone(),
            at
        )
    }
}
