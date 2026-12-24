use super::{
    BatchOutcome, CentralStore, GovernanceCaller, HarnessAccounts, MACHINE_PAGE_BODY_BUDGET_BYTES,
    MachineId, Statement, StoreFailure, StoreResult, TurnGuard, UnixMillis,
    WorkspaceExtensionBundleWire, WorkspaceExtensionsOp, WorkspaceExtensionsRefusal,
    WorkspaceExtensionsReply, WorkspaceId, WorkspaceSkillEntryWire, WorkspaceStores, any, batch,
    corrupt, exact, format_utc_millis, integer, json, number, second_factor_window, skill_digest,
    string, text,
};
use crate::workspace_governance_store::workspace_access::holds_workspace_permission;
use WorkspaceExtensionsRefusal as Denied;
use WorkspaceExtensionsReply as Reply;
use skill_digest::digest;
use workspace_model::workspace_membership::WorkspacePermission;

const WORKSPACE: &str = include_str!("queries/workspace_state.sql");
const ALLOWED: &str = include_str!("queries/machine_allowance.sql");
const READ: &str =
    include_str!("../../../fleet-workspace-service/src/queries/read_extension_bundle.sql");
const UPSERT: &str =
    include_str!("../../../fleet-workspace-service/src/queries/upsert_extension_bundle.sql");
const DRIFT: &str =
    include_str!("../../../fleet-workspace-service/src/queries/drift_extension_projections.sql");

pub(super) fn refused(reason: Denied) -> Reply {
    Reply::Refused { reason }
}
pub(super) fn stored_time(value: &str) -> StoreResult<UnixMillis> {
    let t = chrono::DateTime::parse_from_rfc3339(value).map_err(|_| corrupt("updated_at"))?;
    UnixMillis::try_from(t.timestamp_millis()).map_err(|_| corrupt("updated_at"))
}
impl<H: CentralStore, S: WorkspaceStores> HarnessAccounts<'_, H, S> {
    pub(super) async fn workspace_standing(
        &self,
        id: &WorkspaceId,
    ) -> StoreResult<Result<(), Denied>> {
        let rows = self
            .execution
            .statement_host()
            .read(Statement {
                sql: WORKSPACE,
                args: vec![text(id)],
            })
            .await?;
        let Some(row) = rows.rows.first() else {
            return Ok(Err(Denied::WorkspaceNotFound {}));
        };
        match string(&rows, row, "state")? {
            "active" => Ok(Ok(())),
            "archived" => Ok(Err(Denied::WorkspaceArchived {})),
            _ => Err(corrupt("directory_workspaces.state")),
        }
    }
    pub(super) async fn machine_allowed(
        &self,
        id: &WorkspaceId,
        machine: &MachineId,
    ) -> StoreResult<bool> {
        let rows = self
            .execution
            .statement_host()
            .read(Statement {
                sql: ALLOWED,
                args: vec![text(machine), text(id)],
            })
            .await?;
        let Some(row) = rows.rows.first() else {
            return Ok(false);
        };
        match string(&rows, row, "state")? {
            "active" => Ok(true),
            "withdrawn" => Ok(false),
            _ => Err(corrupt("login_machine_allowances.state")),
        }
    }
    pub(super) async fn workspace_access_for_harness(
        &self,
        caller: &GovernanceCaller,
        id: &WorkspaceId,
        permission: WorkspacePermission,
    ) -> StoreResult<Result<(), Denied>> {
        if !holds_workspace_permission(
            self.execution.statement_host(),
            caller.organization().as_str(),
            id,
            caller.person(),
            permission,
        )
        .await?
        {
            return Ok(Err(if permission == WorkspacePermission::ManageWorkspace {
                Denied::NotWorkspaceManager {}
            } else {
                Denied::NotPermitted {}
            }));
        }
        self.workspace_standing(id).await
    }
    pub(super) async fn bundle(
        &self,
        id: &WorkspaceId,
    ) -> StoreResult<Option<WorkspaceExtensionBundleWire>> {
        let rows = self
            .execution
            .read_workspace(
                id,
                Statement {
                    sql: READ,
                    args: vec![text(id)],
                },
            )
            .await?;
        let Some(r) = rows.rows.first() else {
            return Ok(None);
        };
        let value: WorkspaceExtensionBundleWire =
            json(string(&rows, r, "bundle_json")?, "bundle_json")?;
        if &value.workspace_id != id
            || value.bundle_revision == 0
            || i64::from(value.bundle_revision) != integer(&rows, r, "bundle_revision")?
            || value.digest.as_str() != string(&rows, r, "digest")?
            || digest(&value.skills)? != value.digest
            || value.updated_by_person_id.as_str() != string(&rows, r, "updated_by_person_id")?
            || value.updated_at != stored_time(string(&rows, r, "updated_at")?)?
        {
            return Err(corrupt("bundle_json"));
        }
        Ok(Some(value))
    }
    pub(super) async fn extensions(
        &self,
        caller: &GovernanceCaller,
        op: WorkspaceExtensionsOp,
        turn: TurnGuard<'_>,
    ) -> StoreResult<Reply> {
        use WorkspaceExtensionsOp::{ListProjections, ReadBundle, TriggerSync, UpsertBundle};
        use WorkspacePermission::{ManageWorkspace, UseMachines, ViewWorkspace};
        let (id, permission) = match &op {
            ReadBundle { workspace_id } | ListProjections { workspace_id, .. } => {
                (workspace_id, ViewWorkspace)
            }
            UpsertBundle { workspace_id, .. } => (workspace_id, ManageWorkspace),
            TriggerSync { workspace_id, .. } => (workspace_id, UseMachines),
        };
        if permission != ViewWorkspace && !caller.has_fresh_passkey() {
            return Ok(refused(Denied::SecondFactorRequired {
                within_seconds: second_factor_window()?,
            }));
        }
        if let Err(reason) = self
            .workspace_access_for_harness(caller, id, permission)
            .await?
        {
            return Ok(refused(reason));
        }
        match op {
            ReadBundle { workspace_id } => Ok(self.bundle(&workspace_id).await?.map_or_else(
                || refused(Denied::BundleNotFound {}),
                |bundle| Reply::Bundle { bundle },
            )),
            UpsertBundle {
                workspace_id,
                skills,
                expected_revision,
                ..
            } => {
                self.save_bundle(caller, &workspace_id, skills, expected_revision)
                    .await
            }
            ListProjections {
                workspace_id,
                machine_id,
                after,
                limit,
            } => {
                self.projection_page(&workspace_id, machine_id, after, limit)
                    .await
            }
            TriggerSync {
                workspace_id,
                machine_id,
                harness,
                operation_id,
            } => {
                self.start_projection(
                    caller,
                    &workspace_id,
                    machine_id,
                    harness,
                    operation_id,
                    turn,
                )
                .await
            }
        }
    }
    async fn save_bundle(
        &self,
        caller: &GovernanceCaller,
        id: &WorkspaceId,
        skills: Vec<WorkspaceSkillEntryWire>,
        expected: Option<u32>,
    ) -> StoreResult<Reply> {
        let current = self.bundle(id).await?.map_or(0, |v| v.bundle_revision);
        if expected.unwrap_or(0) != current {
            return Ok(refused(Denied::RevisionConflict {}));
        }
        let Some(revision) = current.checked_add(1) else {
            return Ok(refused(Denied::RevisionConflict {}));
        };
        let now = self.execution.now()?;
        let bundle = WorkspaceExtensionBundleWire {
            workspace_id: id.clone(),
            bundle_revision: revision,
            digest: digest(&skills)?,
            skills,
            updated_by_person_id: caller.person().clone(),
            updated_at: UnixMillis::try_from(now.timestamp_millis())
                .map_err(|_| StoreFailure::Unavailable)?,
        };
        // The closed wire decoder validates names, case collisions, file kinds and credential URLs.
        let encoded = serde_json::to_string(&bundle).map_err(|_| corrupt("bundle"))?;
        if encoded.len() + 1024 > MACHINE_PAGE_BODY_BUDGET_BYTES
            || serde_json::from_str::<WorkspaceExtensionBundleWire>(&encoded).is_err()
        {
            return Ok(refused(Denied::InvalidSkillBundle {}));
        }
        let stamp = text(format_utc_millis(now));
        let upsert = exact(
            UPSERT,
            vec![
                text(self.execution.mint::<String>()?),
                text(id),
                number(revision)?,
                text(bundle.digest.as_str()),
                text(encoded),
                text(caller.person()),
                stamp.clone(),
            ],
        );
        let drift = any(DRIFT, vec![text(id), stamp]);
        match self
            .execution
            .batch_workspace(id, batch(vec![upsert, drift]))
            .await?
        {
            BatchOutcome::Applied { .. } => Ok(Reply::Bundle { bundle }),
            BatchOutcome::GuardFailed { .. } => Ok(refused(Denied::RevisionConflict {})),
            _ => Err(StoreFailure::Unavailable),
        }
    }
}
