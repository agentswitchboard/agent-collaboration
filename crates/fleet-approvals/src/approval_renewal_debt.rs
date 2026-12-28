//! A read-only hint after renewal. Every actual write rechecks the live authority and debt.
use crate::{ApprovalEnrollment, approval_retention::expired_ending_bound};
use approval_request_protocol::ApprovalWindow;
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
    let at = EngineTime::from_timestamp_millis(now.unix_millis()).ok_or_else(invalid)?;
    let statement = checked_engine_statement!(
        query_file,
        [],
        "src/queries/read_approval_renewal_debt.sql",
        organization_id = organization.as_str().to_owned(),
        machine_id = enrollment.machine_id.as_str().to_owned(),
        enrollment_id = enrollment.enrollment_id.as_str().to_owned(),
        lookback = notice_floor_lookback()?,
        cursor = None::<String>,
        router_run = scan.run.as_ref().map(|run| run.as_str().to_owned()),
        notices = SafeInteger::new(i64::from(scan.notices)).map_err(|_| invalid())?,
        excluded_keys = serde_json::to_string(&excluded).map_err(|_| invalid())?,
        ending_bound = expired_ending_bound(at)?,
    );
    let result = store.read(statement).await?;
    let [row] = result.rows.as_slice() else {
        return Err(invalid());
    };
    match row.as_slice() {
        [SqlValue::Integer(owed)] => match owed.get() {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(invalid()),
        },
        _ => Err(invalid()),
    }
}

/// Both indexed reads subtract this from the earliest stored waiting deadline.
/// Only pre-upgrade destinations need the extra day of raw-clock tolerance.
pub(crate) fn notice_floor_lookback() -> Result<SafeInteger, StoreFailure> {
    const LEGACY_MARGIN_MS: i64 = 24 * 60 * 60 * 1_000;
    let invalid = || corrupt("approval_requests.renewal_window");
    let window = ApprovalWindow::from_first_save(EngineTime::UNIX_EPOCH).map_err(|_| invalid())?;
    let window_ms = (window.deadline() - window.raised_at()).num_milliseconds();
    SafeInteger::new(window_ms + LEGACY_MARGIN_MS).map_err(|_| invalid())
}
