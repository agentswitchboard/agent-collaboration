//! The `engine_due_entries` sweeps (R4, R5): a pending approval at its expiry
//! and an approved one at its +10m consume deadline end expired and close
//! their operation not-dispatched; an armed operation at its +60s deadline
//! ends ambiguous and is never retried. Each sweep reads the owner row again
//! and moves only what is due now; anything else is a stale due row.
use super::control_plane::McpControlPlane;
use super::operation_rows::read_operation;
use super::tool_approval_rows::read_tool_approval;
use central_storage::StoreFailure;
use fleet_runtime_ports::CentralStore;
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{McpOperationId, McpToolApprovalId};

/// What one sweep did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpSweepOutcome {
    /// The owner row moved and its due entry went with it.
    Applied,
    /// Nothing was due: the row already moved on, or not yet.
    Stale,
}

impl<Host: CentralStore> McpControlPlane<'_, Host> {
    pub async fn sweep_due_tool_approval(
        &self,
        approval: &McpToolApprovalId,
        now: Timestamp,
    ) -> Result<McpSweepOutcome, StoreFailure> {
        let Some(row) = read_tool_approval(self.host, approval).await? else {
            return Ok(McpSweepOutcome::Stale);
        };
        if !row.is_due(now) {
            return Ok(McpSweepOutcome::Stale);
        }
        Ok(if self.expire_tool_approval(&row, now).await? {
            McpSweepOutcome::Applied
        } else {
            McpSweepOutcome::Stale
        })
    }

    pub async fn sweep_due_operation(
        &self,
        operation: &McpOperationId,
        now: Timestamp,
    ) -> Result<McpSweepOutcome, StoreFailure> {
        let Some(row) = read_operation(self.host, operation).await? else {
            return Ok(McpSweepOutcome::Stale);
        };
        Ok(if self.sweep_armed_operation(&row, now).await? {
            McpSweepOutcome::Applied
        } else {
            McpSweepOutcome::Stale
        })
    }
}
