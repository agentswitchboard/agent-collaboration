//! A person's list, read and decide of `mcp_tool_call` approvals (R4, D7,
//! F-35). One decisive gate per approval: a personal account's approval is
//! seen and decided only by its pinned owner, never even by a Workspace
//! Manager; an org or no-auth approval by any active member holding
//! `ApproveToolCalls`. Only a person decides in v1: no session, bot, pass-on or
//! auto-decide reaches here. A decision never changes a standing rule.
use super::control_plane::{Committed, McpControlPlane, plan_due_entry};
use super::operation_rows::{read_operation, read_operation_canonical_invocation_json};
use super::tool_approval_rows::{ToolApprovalRow, read_tool_approval, read_tool_approval_page};
use super::tool_approval_writes::plan_tool_approval_change;
use super::workspace_policy_rows::read_attachment;
use crate::workspace_governance_store::workspace_access::holds_workspace_permission;
use central_link_protocol::mcp_control_plane_rpc::{
    ApprovalListFilter, MCP_TOOL_ARGUMENTS_PART_MAX_BYTES, McpPersonRefusal, McpPersonReply,
    McpToolApprovalCard, McpToolApprovalDecision, McpToolArguments,
};
use central_storage::StoreFailure;
use fleet_engine::DueKind;
use fleet_runtime_ports::CentralStore;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use std::collections::BTreeMap;
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::mcp_control_plane::{McpAuditActorKind, McpAuditOutcome, McpToolApprovalId};
use workspace_model::workspace_membership::WorkspacePermission;
use workspace_rules::mcp_tool_approval_machine::{
    McpToolApprovalEvent, McpToolApprovalMachine, McpToolApprovalOutcomeError,
    McpToolApprovalRefusal, McpToolApprovalStatus,
};

/// The most approvals one list page holds.
pub const MCP_APPROVAL_PAGE_LIMIT: u16 = 100;

/// Fixed SQL scan batch size for `list_tool_approvals`.
///
/// One more than `MCP_APPROVAL_PAGE_LIMIT` so every legal page size (`1..=100`)
/// that fills from visible rows finishes in one SQL query (including the one
/// lookahead row needed to decide `next`), while small limits such as
/// `limit = 1` still scan hidden runs 101 rows per query instead of row by row.
const MCP_APPROVAL_SCAN_BATCH_SIZE: u16 = MCP_APPROVAL_PAGE_LIMIT + 1;

/// Which caller group an approval's F-35 gate depends on within one
/// `list_tool_approvals` call (where `person` is fixed).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum ApprovalAudience {
    /// No pinned personal owner; requires `ApproveToolCalls` in the workspace.
    AnyApprover,
    /// Pinned to the calling person; requires `ViewWorkspace` in the workspace.
    CallingPerson,
    /// Pinned to another person; always hidden from the calling person.
    OtherPerson,
}

fn refused(reason: McpPersonRefusal) -> McpPersonReply {
    McpPersonReply::Refused { reason }
}

/// Slice one non-empty UTF-8 part of `stored` starting at `from_byte`.
///
/// Stored JSON that is empty or longer than `u32::MAX` bytes is corrupt data.
/// A `from_byte` at or past the end, or inside a UTF-8 character, is refused
/// with `InvalidPosition`. `next_byte` is `None` exactly when the part reaches
/// the end of `stored`.
pub(super) fn slice_tool_arguments_part(
    stored: &str,
    from_byte: u32,
) -> Result<McpPersonReply, StoreFailure> {
    if stored.is_empty() {
        return Err(corrupt("mcp_operations.canonical_invocation_json"));
    }
    let total_bytes = u32::try_from(stored.len())
        .map_err(|_| corrupt("mcp_operations.canonical_invocation_json"))?;
    if from_byte >= total_bytes {
        return Ok(refused(McpPersonRefusal::InvalidPosition));
    }
    let Ok(start) = usize::try_from(from_byte) else {
        return Ok(refused(McpPersonRefusal::InvalidPosition));
    };
    if !stored.is_char_boundary(start) {
        return Ok(refused(McpPersonRefusal::InvalidPosition));
    }
    let cap = start
        .saturating_add(MCP_TOOL_ARGUMENTS_PART_MAX_BYTES)
        .min(stored.len());
    let end = stored.floor_char_boundary(cap);
    let Some(text) = stored.get(start..end).filter(|slice| !slice.is_empty()) else {
        return Err(corrupt("mcp_operations.canonical_invocation_json"));
    };
    let end_u32 =
        u32::try_from(end).map_err(|_| corrupt("mcp_operations.canonical_invocation_json"))?;
    let next_byte = if end_u32 == total_bytes {
        None
    } else {
        Some(end_u32)
    };
    Ok(McpPersonReply::ToolArguments {
        arguments: McpToolArguments::Part {
            text: text.to_owned(),
            from_byte,
            next_byte,
            total_bytes,
        },
    })
}

impl<Host: CentralStore> McpControlPlane<'_, Host> {
    /// Whether `person` may see and decide this approval now (the F-35 gate).
    pub async fn may_decide(
        &self,
        person: &PersonId,
        workspace: &WorkspaceId,
        required_approver: Option<&PersonId>,
    ) -> Result<bool, StoreFailure> {
        let permission = match required_approver {
            Some(owner) if owner != person => return Ok(false),
            Some(_) => WorkspacePermission::ViewWorkspace,
            None => WorkspacePermission::ApproveToolCalls,
        };
        holds_workspace_permission(
            self.host,
            self.organization.as_str(),
            workspace,
            person,
            permission,
        )
        .await
    }

    /// Whether `person` may receive this card on a live push.
    pub async fn may_see_card(
        &self,
        person: &PersonId,
        card: &McpToolApprovalCard,
    ) -> Result<bool, StoreFailure> {
        self.may_decide(
            person,
            &card.workspace_id,
            card.required_approver_person_id.as_ref(),
        )
        .await
    }

    /// The approvals `person` may decide, newest first; others' are omitted.
    pub async fn list_tool_approvals(
        &self,
        person: &PersonId,
        workspace: Option<&WorkspaceId>,
        filter: ApprovalListFilter,
        cursor: Option<&McpToolApprovalId>,
        limit: u16,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let limit = limit.clamp(1, MCP_APPROVAL_PAGE_LIMIT);
        let page_size = usize::from(limit);
        let batch_size = usize::from(MCP_APPROVAL_SCAN_BATCH_SIZE);
        let mut scan_cursor = cursor.cloned();
        let mut approvals: Vec<McpToolApprovalCard> = Vec::with_capacity(page_size);
        // Remember `may_decide` per `(workspace, audience)` within this one
        // call only so scanning hidden or historical rows costs one permission
        // read per distinct pair, never one per row. Nothing is kept across
        // calls.
        let mut permission_cache: BTreeMap<(WorkspaceId, ApprovalAudience), bool> = BTreeMap::new();
        // Walk fixed-size batches until `page_size` visible cards are collected
        // PLUS proof of whether at least one more visible card exists (or the
        // scan ends). `scan_cursor` advances past hidden rows internally so
        // long hidden runs keep scanning without ever exposing a hidden id in
        // `next`.
        loop {
            let batch = read_tool_approval_page(
                self.host,
                workspace,
                filter,
                scan_cursor.as_ref(),
                MCP_APPROVAL_SCAN_BATCH_SIZE,
                now,
            )
            .await?;
            let ended = batch.len() < batch_size;
            for row in batch {
                scan_cursor = Some(row.id.clone());
                if filter == ApprovalListFilter::Waiting && row.is_due(now) {
                    continue;
                }
                let audience = match row.required_approver.as_ref() {
                    None => ApprovalAudience::AnyApprover,
                    Some(owner) if owner == person => ApprovalAudience::CallingPerson,
                    Some(_) => ApprovalAudience::OtherPerson,
                };
                let cache_key = (row.workspace.clone(), audience);
                let permitted = match permission_cache.get(&cache_key) {
                    Some(&allowed) => allowed,
                    None => {
                        let allowed = self
                            .may_decide(person, &row.workspace, row.required_approver.as_ref())
                            .await?;
                        permission_cache.insert(cache_key, allowed);
                        allowed
                    }
                };
                if !permitted {
                    continue;
                }
                if approvals.len() == page_size {
                    let next = approvals.last().map(|card| card.approval_id.clone());
                    return Ok(McpPersonReply::Approvals { approvals, next });
                }
                approvals.push(row.card());
            }
            if ended {
                return Ok(McpPersonReply::Approvals {
                    approvals,
                    next: None,
                });
            }
        }
    }

    /// One approval, only for someone who may decide it.
    pub async fn read_tool_approval_card(
        &self,
        person: &PersonId,
        approval: &McpToolApprovalId,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(row) = read_tool_approval(self.host, approval).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        if !self
            .may_decide(person, &row.workspace, row.required_approver.as_ref())
            .await?
        {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        Ok(McpPersonReply::Approval {
            approval: Box::new(row.card()),
        })
    }

    /// Stored arguments JSON of one approval, read in bounded UTF-8 byte parts.
    ///
    /// Order is fixed: approval lookup (`NotFound`), `may_decide`
    /// (`NotPermitted`), text column read (`Corrupt` on missing row; `Expired`
    /// on NULL), then position check (`InvalidPosition`) and slicing.
    pub async fn read_tool_approval_arguments(
        &self,
        person: &PersonId,
        approval: &McpToolApprovalId,
        from_byte: u32,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(row) = read_tool_approval(self.host, approval).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        if !self
            .may_decide(person, &row.workspace, row.required_approver.as_ref())
            .await?
        {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        let Some(stored) =
            read_operation_canonical_invocation_json(self.host, &row.operation).await?
        else {
            return Err(corrupt("mcp_tool_approval_details.operation_id"));
        };
        let Some(stored) = stored else {
            return Ok(McpPersonReply::ToolArguments {
                arguments: McpToolArguments::Expired {},
            });
        };
        slice_tool_arguments_part(&stored, from_byte)
    }

    /// Approve or decline one pending approval as `person`. Answers with the
    /// card, and that card for the host to push to whoever may see it.
    pub async fn decide_tool_approval(
        &self,
        person: &PersonId,
        approval: &McpToolApprovalId,
        decision: McpToolApprovalDecision,
        now: Timestamp,
    ) -> Result<McpPersonReply, StoreFailure> {
        let Some(row) = read_tool_approval(self.host, approval).await? else {
            return Ok(refused(McpPersonRefusal::NotFound));
        };
        if !self
            .may_decide(person, &row.workspace, row.required_approver.as_ref())
            .await?
        {
            return Ok(refused(McpPersonRefusal::NotPermitted));
        }
        if row.is_due(now) {
            let ended = refused(McpPersonRefusal::AlreadyTerminal);
            self.stage_person_answer(&ended)?;
            self.expire_tool_approval(&row, now).await?;
            return Ok(ended);
        }
        let now_ms = now.timestamp_millis();
        let event = match decision {
            McpToolApprovalDecision::Approve => McpToolApprovalEvent::Approve {
                approver: person.clone(),
                now_ms,
            },
            McpToolApprovalDecision::Decline => McpToolApprovalEvent::Decline {
                approver: person.clone(),
                now_ms,
            },
        };
        let next = match McpToolApprovalMachine::apply(&row.status, event) {
            Ok((status, _)) => row.moved_to(status, now),
            Err(McpToolApprovalOutcomeError::Refused(
                McpToolApprovalRefusal::ApproverNotPermitted,
            )) => {
                return Ok(refused(McpPersonRefusal::NotPermitted));
            }
            Err(_) => return Ok(refused(McpPersonRefusal::AlreadyTerminal)),
        };
        let answer = McpPersonReply::Approval {
            approval: Box::new(next.card()),
        };
        self.stage_person_answer(&answer)?;
        let applied = match &next.status {
            McpToolApprovalStatus::ApprovedUnconsumed { .. } => {
                self.approve(&next, person, now).await?
            }
            McpToolApprovalStatus::Pending { .. }
            | McpToolApprovalStatus::Consumed { .. }
            | McpToolApprovalStatus::Declined { .. }
            | McpToolApprovalStatus::Withdrawn
            | McpToolApprovalStatus::Expired
            | McpToolApprovalStatus::Superseded => {
                self.end_approval(
                    &row,
                    next.clone(),
                    McpAuditActorKind::Person,
                    Some(person.to_string()),
                    now,
                )
                .await?
            }
        };
        if !applied {
            return Ok(refused(McpPersonRefusal::AlreadyTerminal));
        }
        Ok(answer)
    }

    /// Record an approval and move its due entry to the +10m consume deadline.
    /// Write an approval with its moved consume deadline and the approving
    /// person's audit row, in one batch.
    async fn approve(
        &self,
        next: &ToolApprovalRow,
        person: &PersonId,
        now: Timestamp,
    ) -> Result<bool, StoreFailure> {
        let Some(operation) = read_operation(self.host, &next.operation).await? else {
            return Err(corrupt("mcp_tool_approval_details.operation_id"));
        };
        let Some(attachment) = read_attachment(self.host, &next.attachment).await? else {
            return Err(corrupt("mcp_tool_approval_details.attachment_id"));
        };
        let mut statements =
            fleet_engine::DueWritePlan::from(plan_tool_approval_change(next, now)?.to_vec());
        statements.append(plan_due_entry(
            DueKind::McpToolApproval,
            next.id.as_str(),
            next.due_at_ms(),
            now,
        )?);
        statements.push(self.audit(
            &operation,
            McpAuditActorKind::Person,
            Some(person.to_string()),
            &attachment,
            McpAuditOutcome::Approved,
            now,
        )?);
        Ok(self.commit_tool_approval(statements).await? == Committed::Applied)
    }
}
