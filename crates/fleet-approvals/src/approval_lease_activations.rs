//! Central binds a countdown to the live enrollment and exact run that acknowledged it.
use super::{
    ApprovalApplyFailure, ApprovalApplyingStore, ApprovalTransitionOutput, leases::millis,
};
use crate::{
    ApprovalHolderAdmission, ApprovalHolderScope, ApprovalLeaseDelivery, ApprovalReplyAddress,
    ApprovalSessionFacts, ApprovalStoreTransaction, PendingApprovalReply,
    approval_lease_rows::LeaseRow,
};
use approval_request_protocol::{
    ActivateApprovalLeaseAckReply as Ack, ActivateApprovalLeaseRequest,
    ApprovalLeaseEndedReason as Reason, ApprovalLeaseTarget as Target, ApprovalLeaseView,
    CentralTime, ExpireApprovalLeaseReply as Expire,
};
use fleet_runtime_ports::{
    guarded_statements::{any, exact, text},
    stored_values::format_utc_millis,
    workspace_decode_error::corrupt,
};
use workspace_ids::{ApprovalGrantLeaseActivationId, ApprovalGrantLeaseId, CentralSessionId};

impl<T: ApprovalStoreTransaction, S> ApprovalApplyingStore<'_, T, S> {
    pub(super) async fn activate_live_runs(
        &mut self,
        lease: &ApprovalLeaseView,
        now: CentralTime,
    ) -> Result<(), ApprovalApplyFailure> {
        let Some(caps) = self.capabilities else {
            return Ok(());
        };
        for scope in caps.eligible_runs() {
            if &scope.organization_id == self.transaction.organization_id()
                && caps.supports_lease(&scope)
            {
                self.stage_countdown(lease, &scope, now).await?;
            }
        }
        Ok(())
    }

    async fn stage_countdown(
        &mut self,
        lease: &ApprovalLeaseView,
        scope: &ApprovalHolderScope,
        now: CentralTime,
    ) -> Result<(), ApprovalApplyFailure> {
        if lease.ended_at.is_some() || now >= lease.hard_expires_at || now < lease.granted_at {
            return Ok(());
        }
        let id = &lease.approval_grant_lease_id;
        let run = &scope.run.router_run;
        let enrollment = &scope.run.enrollment;
        let target = match &lease.target {
            Target::TopSession { session_id, .. } => text(session_id),
            Target::WorkspaceRoot { .. } => central_storage::SqlValue::Null,
        };
        let activation: ApprovalGrantLeaseActivationId = self
            .row_ids
            .next_id()
            .to_string()
            .parse()
            .map_err(|_| corrupt("activation_id"))?;
        let args = vec![
            text(&activation),
            text(id),
            text(scope.organization_id.as_str()),
            text(&enrollment.machine_id),
            text(enrollment.enrollment_id.as_str()),
            text(run),
            text(format_utc_millis(now)),
            text(&lease.workspace_id),
            target,
        ];
        let inserted = self
            .transaction
            .execute_approval_statement(central_storage::Statement {
                sql: super::lease_queries::STAGE_ACTIVATION,
                args,
            })
            .await?;
        if inserted == 0 {
            let pending = self
                .lease_read(
                    super::lease_queries::PENDING_ACTIVATION,
                    vec![text(id), text(run)],
                )
                .await?;
            if pending.rows.is_empty() {
                return Ok(());
            }
        }
        let remaining_ms =
            u64::try_from(lease.hard_expires_at.timestamp_millis() - now.timestamp_millis())
                .map_err(|_| corrupt("remaining_ms"))?;
        self.lease_deliveries.push(ApprovalLeaseDelivery::Activate(
            scope.clone(),
            ActivateApprovalLeaseRequest {
                approval_grant_lease_id: id.clone(),
                router_run: run.clone(),
                remaining_ms,
                hard_expires_at: lease.hard_expires_at,
            },
        ));
        Ok(())
    }

    pub(super) async fn end_session_leases(
        &mut self,
        session: &CentralSessionId,
        now: CentralTime,
    ) -> Result<(), ApprovalApplyFailure> {
        let rows = self
            .lease_read(
                super::lease_queries::SESSION_GRANTS,
                vec![
                    text(self.transaction.organization_id().as_str()),
                    text(session),
                ],
            )
            .await?;
        for cells in &rows.rows {
            let mut lease = LeaseRow(&rows, cells).decode(self.transaction.organization_id())?;
            self.end_lease(&mut lease, Reason::TargetSessionEnded, now)
                .await?;
        }
        Ok(())
    }

    pub(super) async fn retire_lease_run(
        &mut self,
        scope: &ApprovalHolderScope,
        now: CentralTime,
    ) -> Result<(), ApprovalApplyFailure> {
        let args = vec![
            text(scope.organization_id.as_str()),
            text(&scope.run.router_run),
        ];
        let rows = self
            .lease_read(super::lease_queries::RUN_GRANTS, args)
            .await?;
        if rows.rows.is_empty() {
            return Ok(());
        }
        self.execute_guarded_write(any(
            super::lease_queries::RETIRE_ACTIVATIONS,
            vec![
                millis(now.timestamp_millis())?,
                text(format_utc_millis(now)),
                text(scope.organization_id.as_str()),
                text(&scope.run.router_run),
            ],
        ))
        .await?;
        for cells in &rows.rows {
            let mut lease = LeaseRow(&rows, cells).decode(self.transaction.organization_id())?;
            if matches!(lease.view.target, Target::TopSession { .. }) {
                self.end_lease(&mut lease, Reason::RouterRunRetired, now)
                    .await?;
            }
        }
        Ok(())
    }

    async fn activation_state(
        &mut self,
        id: &ApprovalGrantLeaseId,
        scope: &ApprovalHolderScope,
    ) -> Result<Option<bool>, ApprovalApplyFailure> {
        let rows = self
            .lease_read(
                super::lease_queries::ACTIVATION_STATE,
                vec![
                    text(id),
                    text(&scope.run.router_run),
                    text(scope.organization_id.as_str()),
                    text(&scope.run.enrollment.machine_id),
                    text(scope.run.enrollment.enrollment_id.as_str()),
                ],
            )
            .await?;
        let Some(cells) = rows.rows.first() else {
            return Ok(None);
        };
        let row = LeaseRow(&rows, cells);
        let _: ApprovalGrantLeaseActivationId = row
            .text("activation_id")?
            .parse()
            .map_err(|_| corrupt("activation_id"))?;
        match (
            row.text("activation_state")?,
            row.time("armed_at_ms")?,
            row.time("ended_at_ms")?,
        ) {
            ("pending_arm", None, None) => Ok(Some(false)),
            ("armed", Some(_), None) => Ok(Some(true)),
            ("expired" | "retired" | "cleared", _, Some(_)) => Ok(None),
            _ => Err(corrupt("activation_state").into()),
        }
    }
}

impl<T: ApprovalStoreTransaction, S: ApprovalSessionFacts<T>> ApprovalApplyingStore<'_, T, S> {
    pub async fn offer_run_leases(
        &mut self,
        holder: &ApprovalHolderAdmission,
    ) -> Result<(), ApprovalApplyFailure> {
        let scope = holder.holder_scope();
        if !self
            .capabilities
            .is_some_and(|caps| caps.supports_lease(scope))
            || self.check_holder_fence(scope, true).await?.is_err()
        {
            return Ok(());
        }
        let now = self.sample_applying_time()?;
        let rows = self
            .lease_read(
                super::lease_queries::RECOVER_GRANTS,
                vec![
                    text(scope.organization_id.as_str()),
                    millis(now.timestamp_millis())?,
                ],
            )
            .await?;
        for cells in &rows.rows {
            let mut lease = LeaseRow(&rows, cells).decode(self.transaction.organization_id())?;
            if let Some(reason) =
                lease.invalidation(now, LeaseRow(&rows, cells).current_standing()?)
            {
                self.end_lease(&mut lease, reason, now).await?;
            }
            self.stage_countdown(&lease.view, scope, now).await?;
        }
        Ok(())
    }

    pub async fn acknowledge_lease(
        &mut self,
        holder: &ApprovalHolderAdmission,
        id: ApprovalGrantLeaseId,
    ) -> Result<PendingApprovalReply<Ack>, ApprovalApplyFailure> {
        let scope = holder.holder_scope();
        let now = self.sample_applying_time()?;
        let reply = if let Err(refusal) = self.check_holder_fence(scope, true).await? {
            Ack::AuthorityRefused { refusal }
        } else if let Some(mut lease) = self.lease_by_id(&id).await? {
            self.refresh_lease(&mut lease, now).await?;
            if !self
                .capabilities
                .is_some_and(|caps| caps.supports_lease(scope))
                || !lease.arm(now)
            {
                Ack::AlreadyEnded {}
            } else {
                match self.activation_state(&id, scope).await? {
                    None => Ack::AuthorityRefused {
                        refusal: approval_request_protocol::RunRefusal::RunNotRegistered {},
                    },
                    Some(true) => Ack::Armed {},
                    Some(false) => {
                        self.execute_guarded_write(exact(
                            super::lease_queries::ARM_ACTIVATION,
                            vec![
                                millis(now.timestamp_millis())?,
                                text(format_utc_millis(now)),
                                text(&id),
                                text(&scope.run.router_run),
                            ],
                        ))
                        .await?;
                        self.execute_guarded_write(exact(
                            super::lease_queries::ACTIVATE_GRANT,
                            vec![
                                text(format_utc_millis(now)),
                                text(&id),
                                millis(now.timestamp_millis())?,
                            ],
                        ))
                        .await?;
                        Ack::Armed {}
                    }
                }
            }
        } else {
            Ack::AlreadyEnded {}
        };
        Ok(self.stage_reply(
            ApprovalReplyAddress::Holder(scope.clone()),
            ApprovalTransitionOutput::with_reply(reply),
        ))
    }

    pub async fn expire_lease(
        &mut self,
        holder: &ApprovalHolderAdmission,
        id: ApprovalGrantLeaseId,
    ) -> Result<PendingApprovalReply<Expire>, ApprovalApplyFailure> {
        let scope = holder.holder_scope();
        let now = self.sample_applying_time()?;
        let reply = if let Err(refusal) = self.check_holder_fence(scope, true).await? {
            Expire::AuthorityRefused { refusal }
        } else if let Some(mut lease) = self.lease_by_id(&id).await? {
            if lease.view.ended_at.is_some() {
                Expire::AlreadyEnded {}
            } else if self.activation_state(&id, scope).await? != Some(true) {
                Expire::WrongRun {}
            } else {
                self.end_lease(&mut lease, Reason::RouterExpired, now)
                    .await?;
                Expire::Expired {}
            }
        } else {
            Expire::AlreadyEnded {}
        };
        Ok(self.stage_reply(
            ApprovalReplyAddress::Holder(scope.clone()),
            ApprovalTransitionOutput::with_reply(reply),
        ))
    }
}
