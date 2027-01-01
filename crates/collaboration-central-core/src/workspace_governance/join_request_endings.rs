//! How a pending join request ends (`data-and-access-spec` DA-R3): the join
//! request machine decides, and each ending writes the row's outcome and one
//! governance audit event. Expiry is recorded at `expires_at` by whichever turn
//! first reads the due row, as `system_clock`.
use crate::WorkspaceRuntime;
use crate::governance_list_turn::{ExpiryPass, ListTurn};
use crate::workspace_governance_store::join_request_store::{
    EndedJoinRequest, GovernanceActor, GovernanceSubject, JoinRequestRow, JoinRequestScope,
    plan_end, plan_governance_event, read_pending,
};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_rules::workspace_join_request_machine::{
    JoinRequestEvent, JoinRequestRefusal, SupersedeCause, WorkspaceJoinRequestMachine,
};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// End every due pending request in scope, in its own batch, in the
    /// organization turn (see [`ListTurn`]).
    pub(super) async fn expire_due(
        &self,
        scope: &JoinRequestScope<'_>,
        now: Timestamp,
        list_turn: ListTurn,
    ) -> Result<(), StoreFailure> {
        let host = self.execution.statement_host();
        let any_due = match list_turn {
            ListTurn::Held => true,
            ListTurn::NotHeld => read_pending(host, scope)
                .await?
                .iter()
                .any(|row| row.is_due(now)),
        };
        let ExpiryPass::Expire(_expiry_turn) = self.expiry_pass(list_turn, any_due).await else {
            return Ok(());
        };
        let mut statements = Vec::new();
        for row in read_pending(host, scope).await? {
            if row.is_due(now)
                && let Ok(ended) = self.end_request(
                    &row,
                    JoinRequestEvent::Expire,
                    GovernanceActor::SystemClock,
                    now,
                )?
            {
                statements.extend(ended.statements);
            }
        }
        if statements.is_empty() {
            return Ok(());
        }
        #[cfg(feature = "test-support")]
        self.reached_governance_expiry_commit().await;
        self.run_governance_batch(statements, central_link_protocol::LiveTopicSet::default())
            .await
    }

    /// The statements that expire `row`, which the caller found due.
    pub(super) fn expire_request(
        &self,
        row: &JoinRequestRow,
        now: Timestamp,
    ) -> Result<Vec<GuardedStatement>, StoreFailure> {
        Ok(self
            .end_request(
                row,
                JoinRequestEvent::Expire,
                GovernanceActor::SystemClock,
                now,
            )?
            .map_or_else(|_| Vec::new(), |ended| ended.statements))
    }

    /// Close pending requests in a workspace (for one person, or all): a due
    /// one expires, the rest are superseded by `cause`.
    pub(super) async fn supersede_pending_requests(
        &self,
        workspace: &WorkspaceId,
        person: Option<&PersonId>,
        cause: SupersedeCause,
        actor: GovernanceActor<'_>,
        now: Timestamp,
    ) -> Result<Vec<GuardedStatement>, StoreFailure> {
        let scope = JoinRequestScope::Workspace(workspace);
        let mut statements = Vec::new();
        for row in read_pending(self.execution.statement_host(), &scope).await? {
            if person.is_some_and(|person| &row.requester != person) {
                continue;
            }
            let (event, actor) = if row.is_due(now) {
                (JoinRequestEvent::Expire, GovernanceActor::SystemClock)
            } else {
                (JoinRequestEvent::Supersede(cause), actor)
            };
            if let Ok(ended) = self.end_request(&row, event, actor, now)? {
                statements.extend(ended.statements);
            }
        }
        Ok(statements)
    }

    /// End `row` with `event`, or the machine's refusal.
    pub(super) fn end_request(
        &self,
        row: &JoinRequestRow,
        event: JoinRequestEvent,
        actor: GovernanceActor<'_>,
        now: Timestamp,
    ) -> Result<Result<EndedJoinRequest, JoinRequestRefusal>, StoreFailure> {
        let (status, effect) = match WorkspaceJoinRequestMachine::apply(row.status, event) {
            Ok(outcome) => outcome,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let decided_by = match (event, actor) {
            (JoinRequestEvent::Decide { .. }, GovernanceActor::Person(person)) => {
                Some(person.clone())
            }
            (JoinRequestEvent::Decide { .. }, GovernanceActor::SystemClock) => {
                return Err(corrupt("durable_action_approvals.decided_by_person_id"));
            }
            (
                JoinRequestEvent::Withdraw
                | JoinRequestEvent::Expire
                | JoinRequestEvent::Supersede(_),
                _,
            ) => None,
        };
        // An expiry happened at `expires_at`, whichever turn records it.
        let decided_at = match event {
            JoinRequestEvent::Expire => row.expires_at,
            JoinRequestEvent::Withdraw
            | JoinRequestEvent::Decide { .. }
            | JoinRequestEvent::Supersede(_) => now,
        };
        let ended = JoinRequestRow {
            status,
            decided_by,
            decided_at: Some(decided_at),
            updated_at: now,
            ..row.clone()
        };
        let statements = vec![
            plan_end(&ended)?,
            plan_governance_event(
                &self.execution.mint::<String>()?,
                &ended.workspace_id,
                actor,
                GovernanceSubject::JoinRequest(&ended),
                effect.governance_action,
                &serde_json::json!({
                    "state": status.state(),
                    "resolution": status.resolution(),
                }),
                now,
            )?,
        ];
        Ok(Ok(EndedJoinRequest {
            row: ended,
            statements,
            enroll_requester: effect.enroll_requester,
        }))
    }
}
