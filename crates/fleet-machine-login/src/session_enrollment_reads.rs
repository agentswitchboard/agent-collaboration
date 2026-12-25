//! Machine Login's enrollment projection for session custody.

use central_storage::StoreFailure;
use fleet_identity_protocol::EnrollmentId;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query_as::query_as, types::Type,
};
use std::collections::BTreeMap;
use workspace_ids::MachineId;

use crate::{
    enrollment_reads::lent_read_failure,
    enrollment_row_codec::{StoredAuthorityApprovalRow, StoredAuthorityMachineRow},
    policy::{EnrollmentAuthority, StoredEnrollmentState},
};

/// Facts about one enrollment within the organization transaction.
/// An access-token timeout has no effect on this projection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionEnrollmentStatus {
    Current,
    Ended { at_millis: i64 },
    Unavailable,
}

/// The existing unique active-enrollment index makes it sufficient to validate
/// the one scoped approval against its machine and generation.
pub async fn read_session_enrollment<Transaction: CentralTransaction>(
    tx: &mut Transaction,
    machine_id: &MachineId,
    enrollment_id: &EnrollmentId,
) -> Result<SessionEnrollmentStatus, StoreFailure>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<String>: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    Option<i64>: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    let enrollment_id = enrollment_id.as_str();
    let machine_id = machine_id.as_str();
    #[cfg(all(test, not(target_arch = "wasm32")))]
    let _ = sqlx::query_file_as!(
        StoredSessionEnrollmentRow,
        "src/queries/read_session_enrollment.sql",
        enrollment_id,
        machine_id
    );
    let stored = query_as::<_, StoredSessionEnrollmentRow>(include_str!(
        "queries/read_session_enrollment.sql"
    ))
    .bind(enrollment_id.to_owned())
    .bind(machine_id.to_owned())
    .fetch_optional(tx.executor())
    .await
    .map_err(lent_read_failure)?;
    stored.map_or(Ok(SessionEnrollmentStatus::Unavailable), |row| row.decode())
}

pub async fn read_session_enrollments_batch<Transaction: CentralTransaction>(
    tx: &mut Transaction,
    pairs: &[(MachineId, EnrollmentId)],
) -> Result<
    BTreeMap<
        (MachineId, EnrollmentId),
        fleet_identity_protocol::DisplayStanding<SessionEnrollmentStatus>,
    >,
    StoreFailure,
>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<String>: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    Option<i64>: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    if pairs.is_empty() {
        return Ok(BTreeMap::new());
    }
    let requested = serde_json::to_string(pairs).map_err(|_| corrupt("enrollment pairs"))?;
    #[cfg(all(test, not(target_arch = "wasm32")))]
    let _ = sqlx::query_file_as!(
        StoredSessionEnrollmentRow,
        "src/queries/read_session_enrollments_batch.sql",
        requested
    );
    use sqlx_core::{from_row::FromRow, query::query, row::Row};
    let rows =
        query::<Transaction::Database>(include_str!("queries/read_session_enrollments_batch.sql"))
            .bind(requested)
            .fetch_all(tx.executor())
            .await
            .map_err(lent_read_failure)?;
    let mut results = BTreeMap::new();
    for row in rows {
        let Some(machine) = row
            .try_get::<Option<String>, _>("machine_id")
            .map_err(lent_read_failure)?
        else {
            // The left join found no machine. Its requested pair stays unavailable.
            continue;
        };
        let machine = machine
            .parse()
            .map_err(|_| corrupt("login_machines.machine_id"))?;
        let enrollment = row
            .try_get::<Option<String>, _>("approval_id")
            .map_err(lent_read_failure)?
            .and_then(|value| EnrollmentId::try_from(value).ok())
            .ok_or_else(|| corrupt("login_machine_approvals.approval_id"))?;
        let status = StoredSessionEnrollmentRow::from_row(&row)
            .map_err(lent_read_failure)
            .and_then(StoredSessionEnrollmentRow::decode)
            .map_err(|_| fleet_identity_protocol::UnreadableStanding);
        if results.insert((machine, enrollment), status).is_some() {
            return Err(corrupt("login_machine_approvals.approval_id"));
        }
    }
    for pair in pairs {
        results
            .entry(pair.clone())
            .or_insert(Ok(SessionEnrollmentStatus::Unavailable));
    }
    Ok(results)
}

#[derive(sqlx::FromRow)]
struct StoredSessionEnrollmentRow {
    approval_id: Option<String>,
    machine_id: Option<String>,
    base_generation: i64,
    state: String,
    end_reason: Option<String>,
    machine_client_id: Option<String>,
    last_grant_at: Option<String>,
    ended_at: Option<String>,
    machine_state: Option<String>,
    enrollment_generation: Option<i64>,
}

impl StoredSessionEnrollmentRow {
    fn decode(self) -> Result<SessionEnrollmentStatus, StoreFailure> {
        let machine = StoredAuthorityMachineRow {
            machine_id: self.machine_id.clone(),
            state: self
                .machine_state
                .ok_or_else(|| corrupt("login_machines.state"))?,
            enrollment_generation: self
                .enrollment_generation
                .ok_or_else(|| corrupt("login_machines.enrollment_generation"))?,
        }
        .decode()?;
        let approval = StoredAuthorityApprovalRow {
            approval_id: self.approval_id,
            machine_id: self.machine_id,
            base_generation: self.base_generation,
            state: self.state,
            end_reason: self.end_reason,
            machine_client_id: self.machine_client_id,
            last_grant_at: self.last_grant_at,
            ended_at: self.ended_at,
        }
        .decode()?;
        match approval.state {
            StoredEnrollmentState::Enrolled { .. } => {
                EnrollmentAuthority::from_projection(Some(machine), None, Some(approval))?;
                Ok(SessionEnrollmentStatus::Current)
            }
            StoredEnrollmentState::Revoked { .. } | StoredEnrollmentState::Expired { .. } => {
                let at_millis = approval
                    .ended_at_ms
                    .ok_or_else(|| corrupt("login_machine_approvals.ended_at"))?;
                Ok(SessionEnrollmentStatus::Ended { at_millis })
            }
            StoredEnrollmentState::Approved | StoredEnrollmentState::Lapsed => {
                Ok(SessionEnrollmentStatus::Unavailable)
            }
        }
    }
}
