//! Checked SQL repository helpers for lifetime physical-address claims,
//! scoped single-use reattachment authorizations, and live owner floor checks.
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_identity_protocol::{
    AttachmentGeneration, EnrollmentId, OrganizationId, ReattachmentAuthorizationId, UnixMillis,
};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, query_as::query_as, types::Type,
};
use workspace_ids::{CentralSessionId, MachineId, PersonId, RequestId, SessionId, WorkspaceId};
use workspace_model::workspace_membership::{
    MembershipGeneration, StoredMembershipColumns, WorkspaceRole,
};

use super::{SessionRepository, require_one, store_error};
use crate::session_row::{decode_time, parse};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReattachAuthState {
    Issued,
    Consumed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StoredReattachAuth {
    pub(crate) authorization_id: ReattachmentAuthorizationId,
    pub(crate) operation_id: RequestId,
    pub(crate) central_session_id: CentralSessionId,
    pub(crate) target_machine_id: MachineId,
    pub(crate) target_enrollment_id: EnrollmentId,
    pub(crate) target_agent_session_id: SessionId,
    pub(crate) expected_attachment_generation: AttachmentGeneration,
    pub(crate) authorized_by_person_id: PersonId,
    pub(crate) organization_revision: i64,
    pub(crate) person_revision: i64,
    pub(crate) valid_until_ms: UnixMillis,
    /// The issuer's membership incarnation in the session's workspace when
    /// issued. A row without one (written before 0028) never authorizes.
    pub(crate) authorized_membership_generation: Option<MembershipGeneration>,
    pub(crate) state: ReattachAuthState,
    pub(crate) consumed_at: Option<EngineTime>,
}

#[derive(sqlx::FromRow)]
struct ReattachAuthRow {
    authorization_id: String,
    operation_id: String,
    central_session_id: String,
    target_machine_id: String,
    target_enrollment_id: String,
    target_agent_session_id: String,
    expected_attachment_generation: i64,
    authorized_by_person_id: String,
    organization_revision: i64,
    person_revision: i64,
    valid_until_ms: i64,
    authorized_membership_generation: Option<i64>,
    state: String,
    consumed_at: Option<String>,
    #[expect(dead_code, reason = "selected for schema parity with table columns")]
    created_at: String,
    #[expect(dead_code, reason = "selected for schema parity with table columns")]
    updated_at: String,
}

impl ReattachAuthRow {
    fn decode(self) -> Result<StoredReattachAuth, StoreFailure> {
        let state = match (self.state.as_str(), self.consumed_at) {
            ("issued", None) => (ReattachAuthState::Issued, None),
            ("consumed", Some(at)) => (ReattachAuthState::Consumed, Some(decode_time(at)?)),
            _ => return Err(corrupt("actor_session_reattachment_authorizations.state")),
        };
        Ok(StoredReattachAuth {
            authorization_id: ReattachmentAuthorizationId::try_from(self.authorization_id)
                .map_err(|_| {
                    corrupt("actor_session_reattachment_authorizations.authorization_id")
                })?,
            operation_id: parse(
                &self.operation_id,
                "actor_session_reattachment_authorizations.operation_id",
            )?,
            central_session_id: parse(
                &self.central_session_id,
                "actor_session_reattachment_authorizations.central_session_id",
            )?,
            target_machine_id: parse(
                &self.target_machine_id,
                "actor_session_reattachment_authorizations.target_machine_id",
            )?,
            target_enrollment_id: EnrollmentId::try_from(self.target_enrollment_id).map_err(
                |_| corrupt("actor_session_reattachment_authorizations.target_enrollment_id"),
            )?,
            target_agent_session_id: parse(
                &self.target_agent_session_id,
                "actor_session_reattachment_authorizations.target_agent_session_id",
            )?,
            expected_attachment_generation: AttachmentGeneration::try_from(
                self.expected_attachment_generation,
            )
            .map_err(|_| {
                corrupt("actor_session_reattachment_authorizations.expected_attachment_generation")
            })?,
            authorized_by_person_id: parse(
                &self.authorized_by_person_id,
                "actor_session_reattachment_authorizations.authorized_by_person_id",
            )?,
            organization_revision: self.organization_revision,
            person_revision: self.person_revision,
            valid_until_ms: UnixMillis::try_from(self.valid_until_ms)
                .map_err(|_| corrupt("actor_session_reattachment_authorizations.valid_until_ms"))?,
            authorized_membership_generation: self
                .authorized_membership_generation
                .map(MembershipGeneration::from_stored)
                .transpose()
                .map_err(|_| {
                    corrupt("actor_session_reattachment_authorizations.authorized_membership_generation")
                })?,
            state: state.0,
            consumed_at: state.1,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ClaimOwnerRow {
    central_session_id: String,
}

#[derive(sqlx::FromRow)]
struct MachineExistsRow {
    #[expect(dead_code, reason = "existence probe")]
    machine_id: Option<String>,
}

#[derive(sqlx::FromRow)]
struct MembershipRow {
    state: String,
    role: String,
    membership_generation: i64,
    added_via: String,
    removed_at: Option<String>,
    removed_by_person_id: Option<String>,
}

/// One person's live membership in one workspace.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ActiveMembership {
    pub(crate) generation: MembershipGeneration,
    pub(crate) role: WorkspaceRole,
}

#[derive(sqlx::FromRow)]
struct OwnerFloorsRow {
    org_state: String,
    org_revision: i64,
    person_state: Option<String>,
    person_revision: Option<i64>,
}

macro_rules! read_reattach {
    ($row:ident, $file:literal $(, $input:expr)* $(,)?) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!($row, $file $(, $input)*);
        query_as::<_, $row>(include_str!(concat!("../", $file)))$(.bind($input))*
    }};
}

macro_rules! write_reattach {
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
    pub(crate) async fn address_claim_owner(
        &mut self,
        machine_id: &MachineId,
        agent_session_id: &SessionId,
    ) -> Result<Option<CentralSessionId>, StoreFailure> {
        let row = read_reattach!(
            ClaimOwnerRow,
            "src/queries/read_address_claim_owner.sql",
            machine_id.as_str().to_owned(),
            agent_session_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(store_error)?;
        row.map(|row| {
            parse(
                &row.central_session_id,
                "actor_session_address_claims.central_session_id",
            )
        })
        .transpose()
    }

    pub(crate) async fn insert_address_claim(
        &mut self,
        claim_id: &str,
        central_session_id: &CentralSessionId,
        machine_id: &MachineId,
        agent_session_id: &SessionId,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        let at = format_utc_millis(now);
        write_reattach!(
            self.tx,
            "src/queries/insert_address_claim.sql",
            claim_id.to_owned(),
            central_session_id.as_str().to_owned(),
            machine_id.as_str().to_owned(),
            agent_session_id.as_str().to_owned(),
            at.clone(),
            at
        )
    }

    pub(crate) async fn machine_exists(
        &mut self,
        machine_id: &MachineId,
    ) -> Result<bool, StoreFailure> {
        let row = read_reattach!(
            MachineExistsRow,
            "src/queries/read_machine_exists.sql",
            machine_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(store_error)?;
        Ok(row.is_some())
    }

    pub(crate) async fn owner_floors_still_match(
        &mut self,
        organization_id: &OrganizationId,
        person_id: &PersonId,
        expected_org_revision: i64,
        expected_person_revision: i64,
    ) -> Result<bool, StoreFailure> {
        let row = read_reattach!(
            OwnerFloorsRow,
            "src/queries/read_owner_floors.sql",
            organization_id.as_str().to_owned(),
            person_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(store_error)?;
        Ok(matches!(
            row,
            Some(OwnerFloorsRow {
                org_state,
                org_revision,
                person_state: Some(person_state),
                person_revision: Some(person_revision),
            }) if org_state == "active"
                && org_revision == expected_org_revision
                && person_state == "active"
                && person_revision == expected_person_revision
        ))
    }

    pub(crate) async fn reattach_auth_by_operation(
        &mut self,
        operation_id: &RequestId,
    ) -> Result<Option<StoredReattachAuth>, StoreFailure> {
        let row = read_reattach!(
            ReattachAuthRow,
            "src/queries/read_reattach_auth_by_operation.sql",
            operation_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(store_error)?;
        row.map(ReattachAuthRow::decode).transpose()
    }

    pub(crate) async fn reattach_auth_by_id(
        &mut self,
        authorization_id: &ReattachmentAuthorizationId,
    ) -> Result<Option<StoredReattachAuth>, StoreFailure> {
        let row = read_reattach!(
            ReattachAuthRow,
            "src/queries/read_reattach_auth_by_id.sql",
            authorization_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(store_error)?;
        row.map(ReattachAuthRow::decode).transpose()
    }

    pub(crate) async fn insert_reattach_auth(
        &mut self,
        auth: &StoredReattachAuth,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        let at = format_utc_millis(now);
        // A fresh authorization always records the issuer's incarnation.
        let membership_generation = auth
            .authorized_membership_generation
            .ok_or_else(|| {
                corrupt(
                    "actor_session_reattachment_authorizations.authorized_membership_generation",
                )
            })?
            .to_stored();
        write_reattach!(
            self.tx,
            "src/queries/insert_reattach_auth.sql",
            auth.authorization_id.as_str().to_owned(),
            auth.operation_id.as_str().to_owned(),
            auth.central_session_id.as_str().to_owned(),
            auth.target_machine_id.as_str().to_owned(),
            auth.target_enrollment_id.as_str().to_owned(),
            auth.target_agent_session_id.as_str().to_owned(),
            auth.expected_attachment_generation.as_i64(),
            auth.authorized_by_person_id.as_str().to_owned(),
            auth.organization_revision,
            auth.person_revision,
            auth.valid_until_ms.0,
            membership_generation,
            at.clone(),
            at
        )
    }

    /// The person's active membership in the workspace: its incarnation and
    /// role. `None` when they were never a member or were removed. Every
    /// stored value is decoded, so a damaged row fails as corrupt.
    pub(crate) async fn active_membership(
        &mut self,
        workspace_id: &WorkspaceId,
        person_id: &PersonId,
    ) -> Result<Option<ActiveMembership>, StoreFailure> {
        let row = read_reattach!(
            MembershipRow,
            "src/queries/read_workspace_membership.sql",
            workspace_id.as_str().to_owned(),
            person_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(store_error)?;
        let Some(row) = row else {
            return Ok(None);
        };
        // Every validated value, before any eligibility (DA-R11).
        let membership = StoredMembershipColumns {
            role: &row.role,
            state: &row.state,
            membership_generation: Some(row.membership_generation),
            added_via: &row.added_via,
            removed_at: row.removed_at.as_deref(),
            removed_by_person_id: row.removed_by_person_id.as_deref(),
        }
        .decode()
        .map_err(|column| corrupt(column.stored_name()))?;
        Ok(membership.active_role().map(|role| ActiveMembership {
            generation: membership.generation,
            role,
        }))
    }

    /// The person's membership incarnation in the workspace while active.
    pub(crate) async fn active_membership_generation(
        &mut self,
        workspace_id: &WorkspaceId,
        person_id: &PersonId,
    ) -> Result<Option<MembershipGeneration>, StoreFailure> {
        Ok(self
            .active_membership(workspace_id, person_id)
            .await?
            .map(|membership| membership.generation))
    }

    pub(crate) async fn consume_reattach_auth(
        &mut self,
        authorization_id: &ReattachmentAuthorizationId,
        now: EngineTime,
    ) -> Result<(), StoreFailure> {
        let at = format_utc_millis(now);
        write_reattach!(
            self.tx,
            "src/queries/consume_reattach_auth.sql",
            at.clone(),
            at,
            authorization_id.as_str().to_owned()
        )
    }
}
