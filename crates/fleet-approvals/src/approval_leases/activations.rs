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
        let targets = caps
            .eligible_runs()
            .into_iter()
            .filter(|scope| &scope.organization_id == self.transaction.organization_id())
            .map(|scope| (scope, lease.clone()))
            .collect::<Vec<_>>();
        self.stage_countdowns(&targets, now).await
    }

    // Bound the JSON parameter, not the number of leases. Each batch uses the same
    // applying loan for the eligibility checks, inserts and pending projection.
    async fn stage_countdowns(
        &mut self,
        targets: &[(ApprovalHolderScope, ApprovalLeaseView)],
        now: CentralTime,
    ) -> Result<(), ApprovalApplyFailure> {
        let org = text(self.transaction.organization_id().as_str());
        for batch in targets.chunks(128) {
            let inputs = batch
                .iter()
                .map(|(scope, lease)| {
                    (
                        self.row_ids.next_id().to_string(),
                        lease.approval_grant_lease_id.as_str(),
                        scope.run.router_run.as_str(),
                        scope.run.enrollment.machine_id.as_str(),
                        scope.run.enrollment.enrollment_id.as_str(),
                    )
                })
                .collect::<Vec<_>>();
            let payload = text(
                serde_json::to_string(&inputs).map_err(|_| corrupt("lease activation batch"))?,
            );
            self.execute_guarded_write(any(
                super::lease_queries::STAGE_ACTIVATION,
                vec![payload.clone(), org.clone(), text(format_utc_millis(now))],
            ))
            .await?;
            let pending = self
                .lease_read(
                    super::lease_queries::PENDING_ACTIVATION,
                    vec![payload, org.clone()],
                )
                .await?;
            for cells in &pending.rows {
                let index = usize::try_from(LeaseRow(&pending, cells).number("batch_index!: i64")?)
                    .map_err(|_| corrupt("batch_index"))?;
                let (scope, lease) = batch.get(index).ok_or_else(|| corrupt("batch_index"))?;
                let remaining_ms = u64::try_from(
                    lease.hard_expires_at.timestamp_millis() - now.timestamp_millis(),
                )
                .map_err(|_| corrupt("remaining_ms"))?;
                self.lease_deliveries.push(ApprovalLeaseDelivery::Activate(
                    scope.clone(),
                    ActivateApprovalLeaseRequest {
                        approval_grant_lease_id: lease.approval_grant_lease_id.clone(),
                        router_run: scope.run.router_run.clone(),
                        remaining_ms,
                        hard_expires_at: lease.hard_expires_at,
                    },
                ));
            }
        }
        Ok(())
    }

    pub async fn pending_activation_deadline(
        transaction: &mut T,
        scope: &ApprovalHolderScope,
        id: &ApprovalGrantLeaseId,
        now: CentralTime,
    ) -> Result<Option<CentralTime>, ApprovalApplyFailure> {
        let rows = transaction
            .read_approval_statement(central_storage::Statement {
                sql: super::lease_queries::RETRY_ACTIVATION,
                args: vec![
                    text(id),
                    text(&scope.run.router_run),
                    text(scope.organization_id.as_str()),
                    text(&scope.run.enrollment.machine_id),
                    text(scope.run.enrollment.enrollment_id.as_str()),
                    millis(now.timestamp_millis())?,
                ],
            })
            .await?;
        match rows.rows.first() {
            Some(cells) => Ok(LeaseRow(&rows, cells).time("hard_expires_at_ms")?),
            None => Ok(None),
        }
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
            let Ok(mut lease) = LeaseRow(&rows, cells).decode(self.transaction.organization_id())
            else {
                tracing::error!("skipped unreadable approval lease during session end");
                continue;
            };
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
            let Ok(mut lease) = LeaseRow(&rows, cells).decode(self.transaction.organization_id())
            else {
                tracing::error!("skipped unreadable approval lease during run retirement");
                continue;
            };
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
                    text(&scope.run.enrollment.machine_id),
                    text(scope.run.enrollment.enrollment_id.as_str()),
                ],
            )
            .await?;
        let mut targets = Vec::new();
        for cells in &rows.rows {
            let row = LeaseRow(&rows, cells);
            let (Ok(mut lease), Ok(standing)) = (
                row.decode(self.transaction.organization_id()),
                row.current_standing(),
            ) else {
                tracing::error!("skipped unreadable approval lease during run recovery");
                continue;
            };
            if let Some(reason) = lease.invalidation(now, standing) {
                self.end_lease(&mut lease, reason, now).await?;
            } else if now >= lease.view.granted_at {
                targets.push((scope.clone(), lease.view));
            }
        }
        self.stage_countdowns(&targets, now).await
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
