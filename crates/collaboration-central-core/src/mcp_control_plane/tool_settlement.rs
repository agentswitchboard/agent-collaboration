//! `SettleOperation` and the +60s armed-deadline sweep (R5): a settle needs
//! the operation's lease and arrives before its armed deadline; after the
//! deadline the operation is ambiguous for good and never retried, so a late
//! settle is `AlreadyAmbiguous`.
use super::control_plane::{Committed, McpControlPlane};
use super::operation_rows::{OperationRow, plan_operation_change, read_operation};
use super::workspace_policy_rows::read_attachment;
use central_link_protocol::mcp_control_plane_rpc::{
    McpPortalRefusal, McpPortalReply, McpSettleOutcome, McpSettledAmbiguity,
};
use central_storage::StoreFailure;
use fleet_runtime_ports::CentralStore;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{
    McpAuditActorKind, McpAuditOutcome, McpDispatchLeaseId, McpOperationId,
};
use workspace_rules::mcp_operation_machine::{
    McpOperationEvent, McpOperationMachine, McpOperationOutcomeError, McpOperationRefusal,
    SettledAmbiguousReason,
};

fn refused(reason: McpPortalRefusal) -> McpPortalReply {
    McpPortalReply::Refused { reason }
}

fn settled_ambiguity(reason: McpSettledAmbiguity) -> SettledAmbiguousReason {
    match reason {
        McpSettledAmbiguity::VaultFetchTimeout => SettledAmbiguousReason::VaultFetchTimeout,
        McpSettledAmbiguity::PortalDropped => SettledAmbiguousReason::PortalDropped,
        McpSettledAmbiguity::NetworkError => SettledAmbiguousReason::NetworkError,
    }
}

impl<Host: CentralStore> McpControlPlane<'_, Host> {
    /// Settle an armed operation with its lease.
    pub async fn settle_operation(
        &self,
        operation_id: &McpOperationId,
        lease: &McpDispatchLeaseId,
        outcome: McpSettleOutcome,
        now: Timestamp,
    ) -> Result<McpPortalReply, StoreFailure> {
        let Some(operation) = read_operation(self.host, operation_id).await? else {
            return Ok(refused(McpPortalRefusal::OperationNotFound));
        };
        let (event, result, audit) = match outcome {
            McpSettleOutcome::Completed { result } => {
                let size = u32::try_from(result.to_string().len()).unwrap_or(u32::MAX);
                (
                    McpOperationEvent::SettleCompleted {
                        lease: lease.clone(),
                        now_ms: now.timestamp_millis(),
                        result_size_bytes: size,
                    },
                    Some(result),
                    McpAuditOutcome::Completed,
                )
            }
            McpSettleOutcome::Ambiguous { reason } => (
                McpOperationEvent::SettleAmbiguous {
                    lease: lease.clone(),
                    reason: settled_ambiguity(reason),
                },
                None,
                McpAuditOutcome::Ambiguous,
            ),
        };
        let next = match McpOperationMachine::apply(&operation.status, event) {
            Ok((next, _)) => next,
            Err(McpOperationOutcomeError::Refused(refusal)) => {
                return Ok(refused(match refusal {
                    McpOperationRefusal::LeaseMismatch => McpPortalRefusal::WrongToken,
                    McpOperationRefusal::ResultTooLarge => McpPortalRefusal::ResultTooLarge,
                    McpOperationRefusal::AlreadyAmbiguous => McpPortalRefusal::AlreadyAmbiguous,
                    McpOperationRefusal::ArmedDeadlinePassed => {
                        // Past +60s it is ambiguous whether or not the sweep ran yet.
                        self.sweep_armed_operation(&operation, now).await?;
                        McpPortalRefusal::AlreadyAmbiguous
                    }
                    McpOperationRefusal::DeadlineNotReached => McpPortalRefusal::NotArmed,
                }));
            }
            // A repeat of the settle that completed it.
            Err(McpOperationOutcomeError::Stale) => {
                return Ok(McpPortalReply::Settled {
                    operation_id: operation.id,
                });
            }
            Err(McpOperationOutcomeError::NotAllowed) => {
                return Ok(refused(McpPortalRefusal::NotArmed));
            }
        };
        let Some(attachment) = read_attachment(self.host, &operation.attachment).await? else {
            return Err(corrupt("mcp_operations.attachment_id"));
        };
        let settled = OperationRow {
            status: next,
            ..operation.clone()
        };
        let mut statements = fleet_engine::DueWritePlan::from(vec![plan_operation_change(
            &operation,
            &settled.status,
            result.as_ref(),
            now,
        )?]);
        statements.append(self.operation_due(&settled, now)?);
        statements.push(self.audit(
            &settled,
            McpAuditActorKind::System,
            None,
            &attachment,
            audit,
            now,
        )?);
        if self.commit(statements).await? == Committed::Raced {
            return Ok(refused(McpPortalRefusal::AlreadyAmbiguous));
        }
        Ok(McpPortalReply::Settled {
            operation_id: operation.id,
        })
    }

    /// The +60s sweep: an armed operation past its deadline ends ambiguous,
    /// never retried. Answers whether it moved.
    pub(crate) async fn sweep_armed_operation(
        &self,
        operation: &OperationRow,
        now: Timestamp,
    ) -> Result<bool, StoreFailure> {
        let Ok((next, _)) = McpOperationMachine::apply(
            &operation.status,
            McpOperationEvent::ArmedDeadlineReached {
                now_ms: now.timestamp_millis(),
            },
        ) else {
            return Ok(false);
        };
        let Some(attachment) = read_attachment(self.host, &operation.attachment).await? else {
            return Err(corrupt("mcp_operations.attachment_id"));
        };
        let ambiguous = OperationRow {
            status: next,
            ..operation.clone()
        };
        let mut statements = fleet_engine::DueWritePlan::from(vec![plan_operation_change(
            operation,
            &ambiguous.status,
            None,
            now,
        )?]);
        statements.append(self.operation_due(&ambiguous, now)?);
        statements.push(self.audit(
            &ambiguous,
            McpAuditActorKind::System,
            None,
            &attachment,
            McpAuditOutcome::Ambiguous,
            now,
        )?);
        Ok(self.commit(statements).await? == Committed::Applied)
    }
}
