#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Runs one due MCP deadline under its own attempt record: a tool approval at
//! its pending expiry or +10m consume deadline, or an armed operation at its
//! +60s deadline (`switchboard-mcp-portal` R4, R5). The sweep reads the owner
//! row again, so a row that moved on is stale, never applied twice.

use central_engine_model::{DueRow, InstanceKey, MachineKind};
use central_storage::CorruptReason;
use fleet_contracts::EngineSubject;
use fleet_engine::{CheckedDueFailure, CheckedDueUnit, FleetEngine};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use std::convert::Infallible;
use workspace_model::mcp_control_plane::{McpOperationId, McpToolApprovalId};

use crate::WorkspaceRuntime;
use crate::mcp_control_plane::{McpControlPlane, McpSweepOutcome};

/// The MCP deadline a due row names.
#[derive(Clone, Copy)]
pub(crate) enum McpDueKind {
    ToolApproval,
    Operation,
}

impl McpDueKind {
    pub(crate) fn machine_kind(self) -> MachineKind {
        match self {
            Self::ToolApproval => MachineKind("mcp_tool_approval"),
            Self::Operation => MachineKind("mcp_operation"),
        }
    }
}

/// Each due approval fails alone under its own attempt record.
pub(crate) fn mcp_tool_approval_subject(key: InstanceKey) -> EngineSubject {
    EngineSubject {
        kind: McpDueKind::ToolApproval.machine_kind(),
        key,
    }
}

/// Each armed operation's deadline fails alone under its own attempt record.
pub(crate) fn mcp_operation_subject(key: InstanceKey) -> EngineSubject {
    EngineSubject {
        kind: McpDueKind::Operation.machine_kind(),
        key,
    }
}

fn unreadable_key() -> CheckedDueFailure {
    CheckedDueFailure::Corrupt {
        reason: CorruptReason::BadValue {
            column: "engine_due_entries.subject_key".to_owned(),
        },
    }
}

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    pub(super) async fn dispatch_due_mcp(
        &self,
        engine: &FleetEngine<'_, Self>,
        kind: McpDueKind,
        row: DueRow,
    ) -> (bool, bool) {
        let subject = EngineSubject {
            kind: kind.machine_kind(),
            key: row.key.clone(),
        };
        let ids = self.execution.shared_ids();
        let plane = McpControlPlane::new(
            self.execution.statement_host(),
            ids.as_ref(),
            self.execution.organization(),
        )
        .with_live_changes(&self.live_changes)
        .for_sweep(engine.running_pass());
        engine
            .run_checked_due_machine_instance(
                &subject,
                async {
                    let now = self
                        .execution
                        .now()
                        .map_err(CheckedDueFailure::from_store)?;
                    let swept = match kind {
                        McpDueKind::ToolApproval => {
                            let approval = McpToolApprovalId::try_from(row.key.0.clone())
                                .map_err(|_| unreadable_key())?;
                            plane.sweep_due_tool_approval(&approval, now).await
                        }
                        McpDueKind::Operation => {
                            let operation = McpOperationId::try_from(row.key.0.clone())
                                .map_err(|_| unreadable_key())?;
                            plane.sweep_due_operation(&operation, now).await
                        }
                    }
                    .map_err(CheckedDueFailure::from_store)?;
                    Ok(match swept {
                        McpSweepOutcome::Applied => CheckedDueUnit::<Infallible>::Applied {
                            ready: None,
                            retired_recipient: None,
                        },
                        McpSweepOutcome::Stale => CheckedDueUnit::Stale,
                    })
                },
                |impossible, _| async move { match impossible {} },
            )
            .await
    }
}
