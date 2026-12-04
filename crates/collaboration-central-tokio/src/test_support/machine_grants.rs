//! Central's side of enrolling a fixture machine: the owner approves its device login, Central
//! grants it a machine token, and the owner lets it serve a workspace.
use super::MachineLinkFixture;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::{
    ConformanceResult as Result, session_link_scenarios, signin_fixtures as signed,
};
use router_clock::RuntimeClock;
use serde_json::json;
use workspace_ids::WorkspaceId;

impl MachineLinkFixture {
    /// Approves `machine_id`'s device login and grants it a machine token: the new enrollment
    /// ID and the bearer the machine presents.
    pub async fn grant_machine(
        &self,
        machine_id: &str,
        approval_request: &str,
    ) -> Result<(String, String)> {
        let enrollment = self.approve_machine(machine_id, approval_request).await?;
        let token = self.grant_machine_token(machine_id, &enrollment).await?;
        Ok((enrollment, token))
    }

    /// Approves `machine_id`'s device login as the organization's owner; answers the
    /// enrollment ID Central created.
    pub async fn approve_machine(
        &self,
        machine_id: &str,
        approval_request: &str,
    ) -> Result<String> {
        let organization = self.organization_id.as_str();
        let now = self.clock.utc_now().timestamp();
        let runtime = self.host.central(&self.organization_id).await?;
        let approved = runtime
            .decide_device_login(&serde_json::from_value(json!({
                "organizationId": organization, "approver": signed::OWNER,
                "permissionChecked": "machine:enroll", "requestId": approval_request,
                "machineId": machine_id, "label": "Message unit fixture", "allowedWorkspaces": [],
                "approverSecondFactorAt": now - 60, "codeExpiresAt": now + 600,
            }))?)
            .await?;
        serde_json::to_value(approved)?
            .get("enrollmentId")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "device login approval named no enrollment".into())
    }

    /// The machine token Central grants `enrollment`, signed for `machine_id`.
    pub async fn grant_machine_token(&self, machine_id: &str, enrollment: &str) -> Result<String> {
        let organization = self.organization_id.as_str();
        let now = self.clock.utc_now().timestamp();
        let runtime = self.host.central(&self.organization_id).await?;
        let grant = runtime
            .decide_machine_token(&serde_json::from_value(json!({
                "organizationId": organization, "enrollmentId": enrollment, "clientId": enrollment,
            }))?)
            .await?;
        let expires_at = serde_json::to_value(grant)?
            .get("grantExpiresAt")
            .and_then(serde_json::Value::as_i64)
            .ok_or("machine token grant named no expiry")?;
        signed::machine_token(organization, machine_id, enrollment, now, expires_at)
    }

    /// Lets `machine_id` serve exactly `workspaces`, as the owner's allowance would.
    pub async fn allow_workspaces(
        &self,
        machine_id: &str,
        workspaces: &[WorkspaceId],
    ) -> Result<()> {
        let runtime = self.host.central(&self.organization_id).await?;
        let allowance = StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: collaboration_central_conformance::REPLACE_FIXTURE_ALLOWANCES_SQL,
                    args: vec![
                        SqlValue::Text(serde_json::to_string(workspaces)?),
                        SqlValue::Text(machine_id.to_owned()),
                    ],
                },
                expect: RowExpectation::AtLeastOne,
            }],
            alarm: AlarmUpdate::Unchanged,
        };
        match runtime
            .runtime()
            .statement_host()
            .run_batch(allowance)
            .await?
        {
            BatchOutcome::Applied { .. } => Ok(()),
            other => Err(format!("the workspace allowance was not applied: {other:?}").into()),
        }
    }

    /// Lets another enrolled `machine_id` register sessions in the session
    /// workspace a [`super::start_session_link_fixture`] created (R48).
    pub async fn allow_session_workspace(&self, machine_id: &str) -> Result<()> {
        let runtime = self.host.central(&self.organization_id).await?;
        match runtime
            .runtime()
            .statement_host()
            .run_batch(session_link_scenarios::session_workspace_allowance_batch(
                machine_id,
            ))
            .await?
        {
            BatchOutcome::Applied { .. } => Ok(()),
            other => Err(format!("the session workspace was not allowed: {other:?}").into()),
        }
    }
}
