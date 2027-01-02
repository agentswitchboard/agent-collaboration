//! Grant state, activation rows and the engine deadline move in one applying loan.
use super::{ApprovalApplyFailure, ApprovalApplyingStore};
use crate::{
    ApprovalEvent, ApprovalHolderScope, ApprovalLeaseDelivery, ApprovalState,
    ApprovalStoreTransaction,
    approval_lease_lifecycle::StoredLease,
    approval_lease_rows::{LeaseRow, RETENTION_MS},
    approval_store_scope::decode_holder_scope,
    approval_store_writes::plan_approval_due,
};
use approval_request_protocol::{
    ApprovalLeaseEndedReason as Reason, ApprovalLeaseState as State, ApprovalLeaseTarget as Target,
    ApprovalLeaseTargetKind, CentralTime, ClearApprovalLeaseRequest,
};
use central_engine_model::InstanceKey;
use central_storage::{ReadOutcome, SqlValue, Statement, StoreFailure};
use fleet_engine::{
    DueItemKey, DueKind, DueTableChange, plan_due_item_attempt_clear, plan_due_table_change,
};
use fleet_runtime_ports::{
    guarded_statements::{any, exact, text},
    stored_values::format_utc_millis,
    workspace_decode_error::corrupt,
};
use workspace_ids::{ApprovalGrantLeaseId, CentralSessionId, WorkspaceId};

pub(super) fn millis(value: i64) -> Result<SqlValue, StoreFailure> {
    fleet_signin::authorization_floor_store::integer(value, "approval_grant_leases.millis")
}

fn due_key(id: &ApprovalGrantLeaseId) -> DueItemKey {
    DueItemKey {
        kind: DueKind::ApprovalRequestExpiry,
        subject: InstanceKey(format!("approval-lease:{id}")),
    }
}

pub(super) fn decode_run(row: &LeaseRow<'_>) -> Result<ApprovalHolderScope, StoreFailure> {
    decode_holder_scope(
        row.text("organization_id")?,
        row.text("machine_id")?,
        row.text("enrollment_id")?,
        row.text("router_run_id")?,
    )
}

impl<T: ApprovalStoreTransaction, S> ApprovalApplyingStore<'_, T, S> {
    pub(super) async fn lease_read(
        &mut self,
        sql: &'static str,
        args: Vec<SqlValue>,
    ) -> Result<ReadOutcome, StoreFailure> {
        self.transaction
            .read_approval_statement(Statement { sql, args })
            .await
    }

    pub(super) async fn lease_by_id(
        &mut self,
        id: &ApprovalGrantLeaseId,
    ) -> Result<Option<StoredLease>, StoreFailure> {
        let rows = self
            .lease_read(
                super::lease_queries::READ_GRANT,
                vec![text(id), text(self.transaction.organization_id().as_str())],
            )
            .await?;
        rows.rows
            .first()
            .map(|cells| LeaseRow(&rows, cells).decode(self.transaction.organization_id()))
            .transpose()
    }

    pub(super) async fn set_lease_due(
        &mut self,
        id: &ApprovalGrantLeaseId,
        occurrence: CentralTime,
        now: CentralTime,
    ) -> Result<(), ApprovalApplyFailure> {
        let key = due_key(id);
        self.execute_guarded_write(plan_due_item_attempt_clear(&key))
            .await?;
        self.execute_due_writes(plan_approval_due(key, occurrence, now)?)
            .await
    }

    pub(super) async fn end_lease(
        &mut self,
        lease: &mut StoredLease,
        reason: Reason,
        now: CentralTime,
    ) -> Result<(), ApprovalApplyFailure> {
        if !lease.end(reason, now) {
            return Ok(());
        }
        let id = &lease.view.approval_grant_lease_id;
        let ended = lease.view.ended_at.ok_or_else(|| corrupt("ended_at_ms"))?;
        let erase = CentralTime::from_timestamp_millis(ended.timestamp_millis() + RETENTION_MS)
            .filter(|time| central_engine_model::supported_time(*time))
            .ok_or_else(|| corrupt("erase_after_ms"))?;
        let state = match lease.view.state {
            State::Revoked => "revoked",
            State::Expired => "expired",
            State::TargetEnded => "target_ended",
            State::Active | State::PendingActivation => {
                return Err(corrupt("approval_grant_leases.state").into());
            }
        };
        let code = match reason {
            Reason::HardExpiry => "hard_expiry",
            Reason::RouterExpired => "router_expired",
            Reason::RevokedByPerson => "revoked_by_person",
            Reason::AuthorityStandingChanged => "authority_standing_changed",
            Reason::TargetSessionEnded => "target_session_ended",
            Reason::RouterRunRetired => "router_run_retired",
        };
        self.execute_guarded_write(exact(
            super::lease_queries::END_GRANT,
            vec![
                text(state),
                millis(ended.timestamp_millis())?,
                text(code),
                millis(erase.timestamp_millis())?,
                text(format_utc_millis(ended)),
                text(id),
            ],
        ))
        .await?;
        let rows = self
            .lease_read(super::lease_queries::LIVE_ACTIVATIONS, vec![text(id)])
            .await?;
        for cells in &rows.rows {
            let scope = match decode_run(&LeaseRow(&rows, cells)) {
                Ok(scope) => scope,
                Err(error) => {
                    tracing::error!(
                        approval_grant_lease_id = %id,
                        ?error,
                        "skipped damaged activation row while ending approval lease"
                    );
                    continue;
                }
            };
            if &scope.organization_id != self.transaction.organization_id() {
                tracing::error!(
                    approval_grant_lease_id = %id,
                    "skipped activation row with mismatched organization while ending approval lease"
                );
                continue;
            }
            self.lease_deliveries.push(ApprovalLeaseDelivery::Clear(
                scope.clone(),
                ClearApprovalLeaseRequest {
                    approval_grant_lease_id: id.clone(),
                    router_run: scope.run.router_run,
                },
            ));
        }
        self.execute_guarded_write(any(
            super::lease_queries::END_ACTIVATIONS,
            vec![
                text(if state == "expired" {
                    "expired"
                } else {
                    "cleared"
                }),
                millis(ended.timestamp_millis())?,
                text(format_utc_millis(ended)),
                text(id),
            ],
        ))
        .await?;
        self.set_lease_due(id, erase, now).await
    }

    pub(super) async fn refresh_lease(
        &mut self,
        lease: &mut StoredLease,
        now: CentralTime,
    ) -> Result<(), ApprovalApplyFailure> {
        if lease.view.ended_at.is_some() {
            return Ok(());
        }
        let standing = self
            .transaction
            .approval_grantor_standing(&lease.view.workspace_id, &lease.view.issuer_person_id)
            .await?;
        if let Some(reason) = lease.invalidation(now, standing) {
            self.end_lease(lease, reason, now).await?;
        }
        Ok(())
    }

    pub(super) async fn apply_lease_due(
        &mut self,
        id: &ApprovalGrantLeaseId,
        occurrence: CentralTime,
        now: CentralTime,
    ) -> Result<(), ApprovalApplyFailure> {
        let Some(mut lease) = self.lease_by_id(id).await? else {
            return Err(corrupt("approval_grant_lease_id").into());
        };
        if now < occurrence {
            return Ok(());
        }
        let Some(ended) = lease.view.ended_at else {
            if occurrence == lease.view.hard_expires_at {
                self.end_lease(&mut lease, Reason::HardExpiry, now).await?;
            }
            return Ok(());
        };
        if ended.timestamp_millis() + RETENTION_MS != occurrence.timestamp_millis() {
            return Ok(());
        }
        self.execute_guarded_write(any(
            super::lease_queries::ERASE_ACTIVATION_BATCH,
            vec![text(id)],
        ))
        .await?;
        let remaining = self
            .lease_read(super::lease_queries::REMAINING_ACTIVATION, vec![text(id)])
            .await?;
        if !remaining.rows.is_empty() {
            return self.set_lease_due(id, occurrence, now).await;
        }
        self.execute_guarded_write(exact(
            super::lease_queries::ERASE_GRANT,
            vec![text(id), millis(occurrence.timestamp_millis())?],
        ))
        .await?;
        let key = due_key(id);
        self.execute_guarded_write(plan_due_item_attempt_clear(&key))
            .await?;
        self.execute_due_writes(plan_due_table_change(
            &DueTableChange::RemoveItem(key),
            now,
        )?)
        .await
    }

    pub(super) async fn match_lease(
        &mut self,
        state: &ApprovalState,
        workspace: &WorkspaceId,
        session: &CentralSessionId,
        holder: &ApprovalHolderScope,
        qualifying: &ApprovalHolderScope,
        now: CentralTime,
    ) -> Result<Option<ApprovalEvent>, ApprovalApplyFailure> {
        let ApprovalState::Waiting { saved } = state else {
            return Ok(None);
        };
        let Some(option_id) = saved.raise.unique_allow_once_option() else {
            return Ok(None);
        };
        let Some(caps) = self.capabilities else {
            return Ok(None);
        };
        if !caps.supports_lease(holder) || !caps.supports_lease(qualifying) {
            return Ok(None);
        }
        let enrollment = &qualifying.run.enrollment;
        let rows = self
            .lease_read(
                super::lease_queries::MATCHING_GRANTS,
                vec![
                    text(holder.organization_id.as_str()),
                    text(workspace),
                    text(session),
                    text(&qualifying.run.router_run),
                    text(&enrollment.machine_id),
                    text(enrollment.enrollment_id.as_str()),
                    millis(now.timestamp_millis())?,
                ],
            )
            .await?;
        for cells in &rows.rows {
            let Ok(mut lease) =
                LeaseRow(&rows, cells).decode_armed(self.transaction.organization_id())
            else {
                tracing::error!("unreadable approval lease at human gate, leaving request waiting");
                return Ok(None);
            };
            let id = lease.view.approval_grant_lease_id.clone();
            self.refresh_lease(&mut lease, now).await?;
            if lease.view.state != State::Active || now < lease.view.granted_at {
                continue;
            }
            let target_kind = match lease.view.target {
                Target::TopSession { .. } => ApprovalLeaseTargetKind::TopSession,
                Target::WorkspaceRoot { .. } => ApprovalLeaseTargetKind::WorkspaceRoot,
            };
            if !caps.supports_lease(holder) || !caps.supports_lease(qualifying) {
                return Ok(None);
            }
            return Ok(Some(ApprovalEvent::LeaseDecided {
                key: saved.key.clone(),
                approval_grant_lease_id: id,
                issuer_person_id: lease.view.issuer_person_id,
                target_kind,
                option_id: option_id.clone(),
            }));
        }
        Ok(None)
    }
}
