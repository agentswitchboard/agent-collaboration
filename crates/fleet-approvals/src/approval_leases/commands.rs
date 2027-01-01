//! A web command is bound to the admitted person, current membership and applying transaction.
use super::{ApprovalApplyFailure, ApprovalApplyingStore, leases::millis};
use crate::{
    ApprovalPersonStoreTransaction, approval_lease_rows::LeaseRow,
    approval_workspace_scope::ApprovalWorkspaceScope,
};
use approval_request_protocol::{
    ApprovalLeaseDurationPreset as Preset, ApprovalLeaseEndedReason as Reason,
    ApprovalLeaseState as State, ApprovalLeaseTarget as Target, ApprovalLeaseView, CentralTime,
    GrantApprovalLeaseReply as Grant, GrantApprovalLeaseRequest, ListApprovalLeasesReply as Page,
    RevokeApprovalLeaseReply as Revoke,
};
use central_storage::SqlValue;
use fleet_request_log::{
    decode_organization_request, lookup_organization_request, retain_organization_request,
    strict_cutoff,
};
use fleet_runtime_ports::{
    guarded_statements::{exact, text},
    stored_values::{format_utc_millis, json},
    workspace_decode_error::corrupt,
};
use fleet_signin::{
    ApprovalPersonAdmission,
    approval_person_commands::{
        ApprovalLeaseCommand, ApprovalLeaseListRequest, ApprovalLeaseOperation as Op,
    },
};
use workspace_ids::ApprovalGrantLeaseId;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "operation",
    content = "answer",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum LeaseAnswer {
    Grant(Grant),
    Revoke(Revoke),
    List(Page),
}

impl<T: ApprovalPersonStoreTransaction, S> ApprovalApplyingStore<'_, T, S> {
    pub(super) async fn apply_lease_command(
        &mut self,
        person: &ApprovalPersonAdmission,
        command: &ApprovalLeaseCommand,
        sampled: CentralTime,
    ) -> Result<(LeaseAnswer, bool), ApprovalApplyFailure> {
        let now = self.sample_applying_time()?;
        let (workspace, mut existing) = match &command.operation {
            Op::List(request) => return self.list_leases(person, request, now).await,
            Op::Grant(request) => match &request.target {
                Target::TopSession { workspace_id, .. }
                | Target::WorkspaceRoot { workspace_id } => (workspace_id.clone(), None),
            },
            Op::Revoke(request) => {
                let Some(lease) = self.lease_by_id(&request.approval_grant_lease_id).await? else {
                    return Ok((LeaseAnswer::Revoke(Revoke::NotVisible {}), false));
                };
                (lease.view.workspace_id.clone(), Some(lease))
            }
        };
        let Some(issuer) = self
            .transaction
            .approval_grantor_standing(&workspace, person.person())
            .await?
        else {
            return Ok((
                match command.operation {
                    Op::Grant(_) => LeaseAnswer::Grant(Grant::NotPermitted {}),
                    Op::Revoke(_) => LeaseAnswer::Revoke(Revoke::NotVisible {}),
                    Op::List(_) => return Err(corrupt("lease.operation").into()),
                },
                false,
            ));
        };
        let operation = command
            .operation_id()
            .ok_or_else(|| corrupt("lease.operation_id"))?;
        let digest = command
            .intent_digest()
            .map_err(|_| corrupt("lease.intent"))?;
        let cutoff = strict_cutoff(sampled).to_rfc3339();
        let stored = self
            .transaction
            .read_approval_statement(lookup_organization_request(operation, &cutoff))
            .await?;
        if let Some(saved) = decode_organization_request(&stored)? {
            if self
                .transaction
                .find_person_actor(person.person())
                .await?
                .as_ref()
                != Some(&saved.caller)
                || saved.content_digest != digest
            {
                return Ok((
                    if existing.is_some() {
                        LeaseAnswer::Revoke(Revoke::OperationConflict {})
                    } else {
                        LeaseAnswer::Grant(Grant::OperationConflict {})
                    },
                    false,
                ));
            }
            let answer: LeaseAnswer = json(&saved.answer, "runtime_request_log.lease")?;
            if !matches!(
                (&answer, &command.operation),
                (LeaseAnswer::Grant(_), Op::Grant(_)) | (LeaseAnswer::Revoke(_), Op::Revoke(_))
            ) {
                return Err(corrupt("runtime_request_log.lease").into());
            }
            return Ok((answer, false));
        }
        let answer = match (&command.operation, existing.as_mut()) {
            (Op::Grant(request), None) => {
                let (kind, session) = match &request.target {
                    Target::TopSession { session_id, .. } => {
                        let target = self
                            .lease_read(
                                super::lease_queries::ELIGIBLE_SESSION,
                                vec![text(session_id), text(&workspace)],
                            )
                            .await?;
                        if target.rows.is_empty() {
                            return Ok((LeaseAnswer::Grant(Grant::TargetNotEligible {}), false));
                        }
                        ("top_session", text(session_id))
                    }
                    Target::WorkspaceRoot { .. } => ("workspace_root", SqlValue::Null),
                };
                self.expire_overdue(now).await?;
                let live = self
                    .lease_read(
                        super::lease_queries::LIVE_TARGETS,
                        vec![
                            text(person.organization().as_str()),
                            text(&workspace),
                            text(kind),
                            session.clone(),
                        ],
                    )
                    .await?;
                let duplicate = if let Some(cells) = live.rows.first() {
                    let existing_lease_id = LeaseRow(&live, cells)
                        .text("approval_grant_lease_id")?
                        .parse()
                        .map_err(|_| corrupt("approval_grant_lease_id"))?;
                    let mut prior = self
                        .lease_by_id(&existing_lease_id)
                        .await?
                        .ok_or_else(|| corrupt("approval_grant_lease_id"))?;
                    self.refresh_lease(&mut prior, now).await?;
                    prior.view.ended_at.is_none().then_some(existing_lease_id)
                } else {
                    None
                };
                if let Some(existing_lease_id) = duplicate {
                    LeaseAnswer::Grant(Grant::ActiveLeaseExists { existing_lease_id })
                } else {
                    let id: ApprovalGrantLeaseId = self
                        .row_ids
                        .next_id()
                        .to_string()
                        .parse()
                        .map_err(|_| corrupt("approval_grant_lease_id"))?;
                    let GrantApprovalLeaseRequest {
                        duration_preset,
                        target,
                        ..
                    } = request;
                    let duration = duration_preset.duration_ms();
                    let expiry =
                        CentralTime::from_timestamp_millis(now.timestamp_millis() + duration)
                            .filter(|at| central_engine_model::supported_time(*at))
                            .ok_or_else(|| corrupt("hard_expires_at_ms"))?;
                    let preset = match duration_preset {
                        Preset::OneHour => "1h",
                        Preset::EightHours => "8h",
                        Preset::TwentyFourHours => "24h",
                    };
                    self.execute_guarded_write(exact(
                        super::lease_queries::INSERT_GRANT,
                        vec![
                            text(&id),
                            text(person.organization().as_str()),
                            text(&workspace),
                            text(person.person()),
                            millis(issuer.organization.get())?,
                            millis(issuer.person.get())?,
                            millis(issuer.membership.to_stored())?,
                            millis(
                                i64::try_from(issuer.workspace_auth_epoch.get())
                                    .map_err(|_| corrupt("workspace_auth_epoch"))?,
                            )?,
                            text(kind),
                            session,
                            text(preset),
                            millis(duration)?,
                            millis(now.timestamp_millis())?,
                            millis(expiry.timestamp_millis())?,
                            text(format_utc_millis(now)),
                            text(format_utc_millis(now)),
                        ],
                    ))
                    .await?;
                    self.set_lease_due(&id, expiry, now).await?;
                    let lease = ApprovalLeaseView {
                        approval_grant_lease_id: id,
                        workspace_id: workspace,
                        target: target.clone(),
                        duration_preset: *duration_preset,
                        issuer_person_id: person.person().clone(),
                        granted_at: now,
                        hard_expires_at: expiry,
                        state: State::PendingActivation,
                        ended_at: None,
                        ended_reason: None,
                        armed_run_count: 0,
                    };
                    self.activate_live_runs(&lease, now).await?;
                    LeaseAnswer::Grant(Grant::Granted { lease })
                }
            }
            (Op::Revoke(_), Some(lease)) => {
                self.refresh_lease(lease, now).await?;
                let reply = if lease.view.ended_at.is_some() {
                    Revoke::AlreadyEnded {
                        lease: lease.view.clone(),
                    }
                } else {
                    self.end_lease(lease, Reason::RevokedByPerson, now).await?;
                    Revoke::Revoked {
                        lease: lease.view.clone(),
                    }
                };
                LeaseAnswer::Revoke(reply)
            }
            _ => return Err(corrupt("lease.operation").into()),
        };
        let caller = self
            .transaction
            .resolve_person_actor(person, now, self.row_ids)
            .await?;
        for write in retain_organization_request(
            operation,
            &caller,
            &digest,
            &answer,
            &sampled.to_rfc3339(),
            &cutoff,
        )? {
            self.execute_guarded_write(write).await?;
        }
        Ok((answer, true))
    }

    async fn expire_overdue(&mut self, now: CentralTime) -> Result<(), ApprovalApplyFailure> {
        let rows = self
            .lease_read(
                super::lease_queries::OVERDUE_GRANTS,
                vec![
                    text(self.transaction.organization_id().as_str()),
                    millis(now.timestamp_millis())?,
                ],
            )
            .await?;
        for cells in &rows.rows {
            let Ok(mut lease) = LeaseRow(&rows, cells).decode(self.transaction.organization_id())
            else {
                tracing::error!("skipped unreadable approval lease during overdue cleanup");
                continue;
            };
            self.end_lease(&mut lease, Reason::HardExpiry, now).await?;
        }
        Ok(())
    }

    async fn list_leases(
        &mut self,
        person: &ApprovalPersonAdmission,
        request: &ApprovalLeaseListRequest,
        now: CentralTime,
    ) -> Result<(LeaseAnswer, bool), ApprovalApplyFailure> {
        let scope = ApprovalWorkspaceScope::for_person_admission(self.transaction, person).await?;
        let limit = u16::from(request.limit);
        let rows = self
            .lease_read(
                super::lease_queries::LIST_PAGE,
                vec![
                    text(person.organization().as_str()),
                    text(scope.bound()?),
                    request.workspace_id.as_ref().map_or(SqlValue::Null, text),
                    text(
                        request
                            .cursor
                            .as_ref()
                            .map_or("", ApprovalGrantLeaseId::as_str),
                    ),
                    millis(i64::from(request.include_ended))?,
                    millis(now.timestamp_millis())?,
                    millis(i64::from(limit) + 1)?,
                ],
            )
            .await?;
        let mut items = Vec::new();
        let mut changed = false;
        let mut next = None;
        let more = rows.rows.len() > usize::from(limit);
        for cells in rows.rows.iter().take(usize::from(limit)) {
            let row = LeaseRow(&rows, cells);
            // Advance past a damaged payload when its cursor is still usable.
            if more
                && let Ok(id) = row
                    .text("approval_grant_lease_id")
                    .and_then(|text| text.parse().map_err(|_| corrupt("approval_grant_lease_id")))
            {
                next = Some(id);
            }
            let Ok(mut lease) = row.decode(person.organization()) else {
                tracing::warn!("skipped malformed approval lease on display");
                continue;
            };
            if lease.view.ended_at.is_none() {
                let Ok(standing) = row.current_standing() else {
                    tracing::warn!("skipped approval lease with unreadable issuer standing");
                    continue;
                };
                if let Some(reason) = lease.invalidation(now, standing) {
                    self.end_lease(&mut lease, reason, now).await?;
                    changed = true;
                }
            }
            if request.include_ended || lease.view.ended_at.is_none() {
                items.push(lease.view);
            }
        }
        Ok((LeaseAnswer::List(Page::Page { items, next }), changed))
    }
}
