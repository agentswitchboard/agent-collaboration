//! A read-only hint after renewal. Every actual write rechecks the live authority and debt.
use crate::{ApprovalEnrollment, ApprovalRequestRowId, approval_retention::expired_ending_bound};
use central_engine_model::EngineTime;
use central_storage::{SafeInteger, SqlValue, StoreFailure};
use fleet_engine::checked_engine_statement;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{CentralStore, SyncTime, workspace_decode_error::corrupt};
use workspace_ids::{ApprovalRequestId, CentralSessionId, RouterRunId};

pub enum RenewalItem {
    Ending(ApprovalRequestId, RouterRunId),
    Notice(ApprovalRequestId, CentralSessionId),
}

impl RenewalItem {
    fn exclusion_key(&self) -> String {
        match self {
            Self::Ending(request, run) => format!("h{request}{run}"),
            Self::Notice(request, session) => format!("n{request}{session}"),
        }
    }
}

pub struct RenewalScan {
    pub run: Option<RouterRunId>,
    pub notices: bool,
    pub excluded: Vec<RenewalItem>,
}

pub async fn read_renewal_debt(
    store: &impl CentralStore,
    organization: &OrganizationId,
    enrollment: &ApprovalEnrollment,
    scan: RenewalScan,
    now: SyncTime,
) -> Result<bool, StoreFailure> {
    let invalid = || corrupt("approval_requests.renewal_debt");
    let excluded: Vec<_> = scan
        .excluded
        .iter()
        .map(RenewalItem::exclusion_key)
        .collect();
    let (mut deadline, mut id) = (0_i64, String::new());
    let at = EngineTime::from_timestamp_millis(now.unix_millis()).ok_or_else(invalid)?;
    let exclusions = serde_json::to_string(&excluded).map_err(|_| invalid())?;
    loop {
        let statement = checked_engine_statement!(
            query_file,
            [],
            "src/queries/read_approval_renewal_debt.sql",
            organization_id = organization.as_str().to_owned(),
            machine_id = enrollment.machine_id.as_str().to_owned(),
            enrollment_id = enrollment.enrollment_id.as_str().to_owned(),
            router_run = scan.run.as_ref().map(|run| run.as_str().to_owned()),
            notices = SafeInteger::new(i64::from(scan.notices)).map_err(|_| invalid())?,
            after_deadline = SafeInteger::new(deadline).map_err(|_| invalid())?,
            after_row = id.clone(),
            excluded_keys = exclusions.clone(),
            ending_bound = expired_ending_bound(at)?,
        );
        let result = store.read(statement).await?;
        let [row] = result.rows.as_slice() else {
            return Err(invalid());
        };
        match row.as_slice() {
            [SqlValue::Integer(owed), _, _] if i64::from(*owed) == 1 => return Ok(true),
            [SqlValue::Integer(owed), SqlValue::Null, SqlValue::Null] if i64::from(*owed) == 0 => {
                return Ok(false);
            }
            [
                SqlValue::Integer(owed),
                SqlValue::Integer(next),
                SqlValue::Text(row_id),
            ] if i64::from(*owed) == 0 => {
                let row_id = ApprovalRequestRowId::parse(row_id)?;
                if (i64::from(*next), row_id.as_str()) <= (deadline, id.as_str()) {
                    return Err(invalid());
                }
                deadline = i64::from(*next);
                id = row_id.as_str().to_owned();
            }
            _ => return Err(invalid()),
        }
    }
}
