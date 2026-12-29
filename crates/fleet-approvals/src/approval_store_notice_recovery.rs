//! Recover durable unread session notices for the welcomed machine.
use std::collections::BTreeSet;

use approval_request_protocol::{ApprovalRequestId, CentralTime};
use central_engine_model::InstanceKey;
use central_storage::{SafeInteger, StoreFailure};
#[cfg(test)]
use fleet_engine::owner_sql::CheckedStorage;
use fleet_engine::{checked_engine_statement, checked_subject_projection};
use fleet_identity_protocol::OrganizationId;
use fleet_machine_login::link_authority::ValidatedMachineConnection;
use fleet_runtime_ports::workspace_decode_error::corrupt;

use super::{ApprovalApplyFailure, ApprovalApplyingStore};
use crate::{
    ApprovalSession, ApprovalSessionFacts, ApprovalState, CommittedApprovalNotice,
    approval_store_reads::{
        ApprovalReadRecord, read_approval_by_row_id, read_parent_approval_request,
    },
    approval_store_scope::{ApprovalDestinationRowId, ApprovalRequestRowId},
    approval_store_transaction::ApprovalStoreTransaction,
};

const NOTICE_PAGE_SIZE: i64 = 100;

checked_subject_projection!(NoticeRow {
    approval_destination_id: String,
    approval_row_id: String,
});

#[cfg(test)]
type CheckedNoticeRow = NoticeRow<CheckedStorage>;

pub struct ApprovalNoticeCursor(String);

pub enum ApprovalNoticeRecovery {
    NoneOwed,
    Page { next: Option<ApprovalNoticeCursor> },
}

impl<Transaction, Sessions> ApprovalApplyingStore<'_, Transaction, Sessions>
where
    Transaction: ApprovalStoreTransaction,
    Sessions: ApprovalSessionFacts<Transaction>,
{
    pub async fn owed_notice_deadline(
        &mut self,
        organization: &OrganizationId,
        session: &ApprovalSession,
        request_id: &ApprovalRequestId,
    ) -> Result<Option<CentralTime>, ApprovalApplyFailure> {
        let at = self.sample_applying_time()?;
        let Some(record) =
            read_parent_approval_request(self.transaction, organization, request_id, session, at)
                .await?
        else {
            return Ok(None);
        };
        let ApprovalState::Waiting { saved } = record.state else {
            return Ok(None);
        };
        let Some(destination) = record
            .session_destinations
            .iter()
            .find(|destination| &destination.session == session)
        else {
            return Ok(None);
        };
        let deadline = saved.window.deadline();
        Ok(
            (destination.first_read_at.is_none() && self.sample_applying_time()? < deadline)
                .then_some(deadline),
        )
    }

    pub async fn recover_machine_notices(
        &mut self,
        machine: &ValidatedMachineConnection,
        after: Option<&ApprovalNoticeCursor>,
    ) -> Result<ApprovalNoticeRecovery, ApprovalApplyFailure> {
        let organization = machine.organization_id();
        if self.transaction.organization_id() != organization {
            return Err(corrupt("approval_request_destinations.notice_scope").into());
        }
        let at = self.sample_applying_time()?;
        let statement = checked_engine_statement!(
            query_file_as,
            [CheckedNoticeRow],
            "src/queries/read_approval_notices.sql",
            organization = organization.as_str().to_owned(),
            machine = machine.machine_id().as_str().to_owned(),
            enrollment = machine.enrollment_id().as_str().to_owned(),
            lookback = crate::approval_renewal_debt::notice_floor_lookback()?,
            cursor = after.map(|cursor| cursor.0.clone()),
            limit = SafeInteger::new(NOTICE_PAGE_SIZE)
                .map_err(|_| corrupt("approval_request_destinations.notice_page"))?,
        );
        let rows = self.transaction.read_approval_statement(statement).await?;
        if rows.rows.is_empty() {
            return Ok(ApprovalNoticeRecovery::NoneOwed);
        }
        let mut cursor = None;
        let mut expired = BTreeSet::new();
        for cells in &rows.rows {
            let raw_id = fleet_runtime_ports::stored_values::string(
                &rows,
                cells,
                "approval_destination_id",
            )?;
            let notice = match NoticeRow::read_named(&rows, cells) {
                Ok(notice) => notice,
                Err(error) => {
                    fold_notice_recovery_step(
                        &mut cursor,
                        raw_id,
                        RecoveryStep::Inspect(NoticeRowInspection::RowFailure(error.into())),
                    )?;
                    continue;
                }
            };
            let inspected =
                inspect_notice_recovery_row(self.transaction, machine, at, &notice).await;
            match fold_notice_recovery_step(&mut cursor, raw_id, RecoveryStep::Inspect(inspected))?
            {
                NoticeRowAction::Offer(offer) => self.notice_offers.push(offer),
                NoticeRowAction::ExpireDeadline { row_id, deadline }
                    if expired.insert(row_id.clone()) =>
                {
                    // Once a deadline write begins even corrupt state must abort this page.
                    let result = self
                        .apply_approval_deadline(&InstanceKey(row_id.as_str().to_owned()), deadline)
                        .await;
                    fold_notice_recovery_step(
                        &mut cursor,
                        raw_id,
                        RecoveryStep::Applied(result.map(|_| ())),
                    )?;
                }
                NoticeRowAction::Skip | NoticeRowAction::ExpireDeadline { .. } => {}
            }
        }
        let page_size = usize::try_from(NOTICE_PAGE_SIZE)
            .map_err(|_| corrupt("approval_request_destinations.notice_page"))?;
        let next = if rows.rows.len() == page_size {
            cursor
        } else {
            None
        };
        Ok(ApprovalNoticeRecovery::Page { next })
    }
}

enum NoticeRowAction {
    Offer(CommittedApprovalNotice),
    ExpireDeadline {
        row_id: ApprovalRequestRowId,
        deadline: CentralTime,
    },
    Skip,
}

enum NoticeRowInspection {
    Action(NoticeRowAction),
    ScopeViolation(StoreFailure),
    RowFailure(ApprovalApplyFailure),
}

enum RecoveryStep {
    Inspect(NoticeRowInspection),
    Applied(Result<(), ApprovalApplyFailure>),
}

fn fold_notice_recovery_step(
    cursor: &mut Option<ApprovalNoticeCursor>,
    raw_id: &str,
    step: RecoveryStep,
) -> Result<NoticeRowAction, ApprovalApplyFailure> {
    let inspected = match step {
        RecoveryStep::Applied(result) => return result.map(|()| NoticeRowAction::Skip),
        RecoveryStep::Inspect(result) => result,
    };
    *cursor = Some(ApprovalNoticeCursor(raw_id.to_owned()));
    match inspected {
        NoticeRowInspection::Action(action) => Ok(action),
        NoticeRowInspection::ScopeViolation(failure) => Err(failure.into()),
        NoticeRowInspection::RowFailure(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
            reason,
        })) => {
            tracing::warn!(approval_destination_id = %fleet_runtime_ports::log_safe_identifier(raw_id), ?reason, message = "skipping corrupt approval notice row during recovery");
            Ok(NoticeRowAction::Skip)
        }
        NoticeRowInspection::RowFailure(other) => Err(other),
    }
}

async fn read_notice_request(
    transaction: &mut impl ApprovalStoreTransaction,
    notice: &NoticeRow,
) -> Result<
    (
        ApprovalDestinationRowId,
        ApprovalRequestRowId,
        ApprovalReadRecord,
    ),
    StoreFailure,
> {
    let destination =
        ApprovalDestinationRowId::parse(notice.approval_destination_id.stored_text()?)?;
    let row_id = ApprovalRequestRowId::parse(notice.approval_row_id.stored_text()?)?;
    let record = read_approval_by_row_id(transaction, &row_id)
        .await?
        .ok_or_else(|| corrupt("approval_request_destinations.notice_request"))?;
    Ok((destination, row_id, record))
}

async fn inspect_notice_recovery_row(
    transaction: &mut impl ApprovalStoreTransaction,
    machine: &ValidatedMachineConnection,
    at: CentralTime,
    notice: &NoticeRow,
) -> NoticeRowInspection {
    let (destination, row_id, record) = match read_notice_request(transaction, notice).await {
        Ok(row) => row,
        Err(failure) => return NoticeRowInspection::RowFailure(failure.into()),
    };
    let Some(member) = record
        .session_destinations
        .iter()
        .find(|member| member.row_id == destination)
        .filter(|member| {
            &member.session.enrollment.machine_id == machine.machine_id()
                && &member.session.enrollment.enrollment_id == machine.enrollment_id()
        })
    else {
        return NoticeRowInspection::ScopeViolation(corrupt(
            "approval_request_destinations.notice_scope",
        ));
    };
    let ApprovalState::Waiting { saved } = record.state else {
        return NoticeRowInspection::Action(NoticeRowAction::Skip);
    };
    if member.first_read_at.is_some() {
        return NoticeRowInspection::Action(NoticeRowAction::Skip);
    }
    let deadline = saved.window.deadline();
    if at >= deadline {
        return NoticeRowInspection::Action(NoticeRowAction::ExpireDeadline { row_id, deadline });
    }
    NoticeRowInspection::Action(NoticeRowAction::Offer(CommittedApprovalNotice::new(
        machine.organization_id().clone(),
        member.session.clone(),
        saved.key.request_id,
    )))
}

#[cfg(test)]
#[path = "approval_store_notice_recovery_test.rs"]
mod tests;
