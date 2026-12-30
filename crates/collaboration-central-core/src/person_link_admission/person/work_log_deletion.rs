//! A confirmed deletion keeps the entry and its original audit identity. The
//! workspace and organization stores commit independently, so a retry must
//! finish the proposal scrub even if the workspace already committed.
use super::{PersonLinkReply, committed_write_reply, person_call_reply};
use crate::{
    WorkspaceRuntime, central_statement_values::applied, person_event::PersonEvent,
    workspace_governance_store::workspace_access::holds_workspace_permission,
};
use central_link_protocol::{
    CorrelationId, LinkCallRefusal, TypedCallResult,
    person_link_rpc::{
        PersonDeleteWorkLogText, PersonDeleteWorkLogTextReply as Reply, PersonDeleteWorkLogTextRpc,
    },
};
use central_person_link::PersonSocketAttachment;
use central_storage::{AlarmUpdate, SqlValue, Statement, StatementBatch, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use fleet_runtime_ports::{
    CentralStore, WorkspaceStores,
    guarded_statements::{exact, text},
    stored_values::{column, format_utc_millis, string},
    workspace_decode_error::corrupt,
};
use workspace_ids::{PersonId, WorkLogEntryId, WorkspaceId};
use workspace_model::{Timestamp, workspace_membership::WorkspacePermission};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_person_delete_work_log_text(
        &self,
        completed: &mut PersonEvent,
        connection: &PersonSocketAttachment,
        correlation: CorrelationId,
        request: Envelope<OrganizationId, PersonDeleteWorkLogText>,
    ) -> Result<PersonLinkReply, StoreFailure> {
        let workspace = &request.body.workspace_id;
        let _workspace = self
            .execution
            .workspace_turns()
            .take(workspace)
            .await
            .before_reply(&completed.turns);
        let _central = self
            .execution
            .take_central_turn()
            .await
            .before_reply(&completed.turns);
        if self.current_person_link_floors(connection).await?.is_none() {
            return Ok(PersonLinkReply::Reconnect);
        }
        if &request.target != connection.organization()
            || !connection.client_type().allows_approval()
            || !holds_workspace_permission(
                self.execution.statement_host(),
                connection.organization().as_str(),
                workspace,
                connection.person(),
                WorkspacePermission::ManageWorkspace,
            )
            .await?
        {
            return Ok(person_call_reply(
                correlation,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                },
            ));
        }
        let result = if request.body.confirm_permanent_delete {
            self.delete_work_log_text_held(connection, workspace, &request.body.entry_id, completed)
                .await
        } else {
            Ok(Reply::InvalidInput {})
        };
        committed_write_reply::<PersonDeleteWorkLogTextRpc>(correlation, request.target, result)
    }

    async fn delete_work_log_text_held(
        &self,
        connection: &PersonSocketAttachment,
        workspace: &WorkspaceId,
        entry: &WorkLogEntryId,
        completed: &mut PersonEvent,
    ) -> Result<Reply, StoreFailure> {
        let Some(deleted) = self.work_log_text_deleted(workspace, entry).await? else {
            return Ok(Reply::NotFound {});
        };
        let proposal = self
            .read_owner_decision_proposal(entry)
            .await?
            .filter(|(_, stored)| &stored.proposal.workspace_id == workspace);
        let now = self.execution.now()?;
        if !connection.is_current(now.timestamp_millis()) {
            return Err(StoreFailure::Unavailable);
        }
        let stamp = format_utc_millis(now);
        if !deleted {
            let clear = exact(
                "UPDATE workspace_work_log_entries SET body='',text_deleted_at=?1,
                 text_deleted_by_person_id=?2,updated_at=?1
                 WHERE entry_id=?3 AND text_deleted_at IS NULL AND text_deleted_by_person_id IS NULL",
                vec![text(&stamp), text(connection.person()), text(entry)],
            );
            applied(
                self.execution
                    .batch_workspace(
                        workspace,
                        StatementBatch {
                            statements: vec![clear],
                            alarm: AlarmUpdate::Unchanged,
                        },
                    )
                    .await?,
            )?;
        }
        completed.committed = true;
        if let Some((_, stored)) = proposal
            && !stored.text_deleted
        {
            let scrub = exact(
                "UPDATE approval_owner_decision_proposals
                 SET draft_json=json_replace(draft_json,'$.body',''),updated_at=?1
                 WHERE entry_id=?2 AND workspace_id=?3 AND json_type(draft_json,'$.body')='text'",
                vec![text(stamp), text(entry), text(workspace)],
            );
            // A partial commit is never described as a rollback or a success.
            self.execution
                .statement_host()
                .run_batch(StatementBatch {
                    statements: vec![scrub],
                    alarm: AlarmUpdate::Unchanged,
                })
                .await
                .and_then(applied)
                .map_err(|_| StoreFailure::AnswerLost)?;
        }
        Ok(Reply::Deleted {
            entry_id: entry.clone(),
        })
    }

    /// Check persisted evidence independently of the display text. A person
    /// may have written the placeholder literally in an ordinary entry.
    pub(crate) async fn work_log_text_deleted(
        &self,
        workspace: &WorkspaceId,
        entry: &WorkLogEntryId,
    ) -> Result<Option<bool>, StoreFailure> {
        let statement = Statement {
            sql: "SELECT body,text_deleted_at,text_deleted_by_person_id FROM workspace_work_log_entries WHERE entry_id=?1",
            args: vec![text(entry)],
        };
        let rows = self.execution.read_workspace(workspace, statement).await?;
        let row = match rows.rows.as_slice() {
            [] => return Ok(None),
            [row] => row,
            _ => return Err(corrupt("workspace_work_log_entries.entry_id")),
        };
        let body = string(&rows, row, "body")?;
        match (
            column(&rows, row, "text_deleted_at")?,
            column(&rows, row, "text_deleted_by_person_id")?,
        ) {
            (SqlValue::Null, SqlValue::Null) if !body.is_empty() => Ok(Some(false)),
            (SqlValue::Text(at), SqlValue::Text(by))
                if body.is_empty()
                    && at.parse::<Timestamp>().is_ok()
                    && by.parse::<PersonId>().is_ok() =>
            {
                Ok(Some(true))
            }
            _ => Err(corrupt("workspace_work_log_entries.text_deleted_at")),
        }
    }
}
