//! Org-level workspace settings (`data-and-access-spec` DA-R4,
//! `workspace-collaboration/D9`): a `ManageOrgWorkspaceSettings` holder with a
//! fresh second factor renames, describes, archives or unarchives a workspace
//! without joining it. Archiving supersedes pending join requests; the answer
//! never says how many.
use super::replay::{Retained, digest};
use crate::WorkspaceRuntime;
use crate::workspace_governance_store::caller::{GovernanceCaller, second_factor_window};
use crate::workspace_governance_store::join_request_store::{
    GovernanceActor, GovernanceSubject, plan_governance_event,
};
use central_link_protocol::person_link_rpc::{
    FieldPatch, OrgWorkspaceTargetState, OrganizationWorkspace, OrganizationWorkspaceState,
    UpdateOrgWorkspaceSettings, UpdateOrgWorkspaceSettingsRefusal as Refusal,
    UpdateOrgWorkspaceSettingsReply as Reply,
};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_contracts::{DirectoryWorkspace, WorkspaceDirectory};
use fleet_runtime_ports::{
    CentralStore, WorkspaceStores,
    guarded_statements::{exact, text},
    workspace_decode_error::corrupt,
};
use fleet_signin::FleetPermission;
use fleet_workspace_directory::CentralWorkspaceDirectory;
use workspace_model::workspace_membership::GovernanceEventAction;
use workspace_model::{Description, ResourceName, Timestamp, WorkspaceState};
use workspace_rules::workspace_join_request_machine::SupersedeCause;

fn refused(reason: Refusal) -> Reply {
    Reply::Refused { reason }
}

fn stored_state(state: WorkspaceState) -> &'static str {
    match state {
        WorkspaceState::Active => "active",
        WorkspaceState::Archived => "archived",
    }
}

/// The directory entry an org admin sees: metadata only.
fn project(workspace: DirectoryWorkspace) -> OrganizationWorkspace {
    OrganizationWorkspace {
        workspace_id: workspace.workspace_id,
        name: workspace.name,
        description: workspace.description,
        state: match workspace.state {
            WorkspaceState::Active => OrganizationWorkspaceState::Active,
            WorkspaceState::Archived => OrganizationWorkspaceState::Archived,
        },
    }
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Answer one org settings update while holding the organization turn.
    pub(crate) async fn execute_org_workspace_settings_held(
        &self,
        caller: &GovernanceCaller,
        request: UpdateOrgWorkspaceSettings,
        now: Timestamp,
    ) -> Result<Reply, StoreFailure> {
        if !caller.permits(FleetPermission::ManageOrgWorkspaceSettings) {
            return Ok(refused(Refusal::NotPermitted {}));
        }
        if !caller.has_fresh_second_factor() {
            return Ok(refused(Refusal::SecondFactorRequired {
                within_seconds: second_factor_window()?,
            }));
        }
        if request.name.is_none()
            && matches!(request.description, FieldPatch::Unchanged {})
            && request.target_state.is_none()
        {
            return Ok(refused(Refusal::EmptyPatch {}));
        }
        let actor = self
            .plan_verified_person_actor(caller.person(), now)
            .await?;
        let digest = digest(&request)?;
        match self
            .retained_governance_answer::<Reply>(&request.operation_id, &actor.actor, &digest, now)
            .await?
        {
            Retained::Same(answer) => return Ok(answer),
            Retained::Conflict => return Ok(refused(Refusal::OperationConflict {})),
            Retained::Absent => {}
        }
        let (answer, planned) = self.plan_settings(caller, &request, now).await?;
        let topics = (!matches!(answer, Reply::Refused { .. }))
            .then_some(central_link_protocol::LiveTopic::Workspaces)
            .into_iter()
            .collect();
        let mut statements = caller.floor_guards()?;
        statements.extend(actor.statements);
        statements.extend(planned);
        self.commit_governance(
            &request.operation_id,
            &actor.actor,
            &digest,
            &answer,
            now,
            statements,
            topics,
        )
        .await?;
        Ok(answer)
    }

    async fn plan_settings(
        &self,
        caller: &GovernanceCaller,
        request: &UpdateOrgWorkspaceSettings,
        now: Timestamp,
    ) -> Result<(Reply, Vec<GuardedStatement>), StoreFailure> {
        let directory = CentralWorkspaceDirectory::new(self.execution.statement_host());
        let Some(current) = directory.read_by_id(&request.workspace_id).await? else {
            return Ok((refused(Refusal::WorkspaceNotFound {}), Vec::new()));
        };
        let state = match request.target_state {
            None => current.state,
            Some(target) => {
                let target = match target {
                    OrgWorkspaceTargetState::Active => WorkspaceState::Active,
                    OrgWorkspaceTargetState::Archived => WorkspaceState::Archived,
                };
                if target == current.state {
                    return Ok((refused(Refusal::InvalidStateTransition {}), Vec::new()));
                }
                target
            }
        };
        let name = match &request.name {
            None => current.name.clone(),
            Some(name) => {
                let name = ResourceName::try_from(String::from(name.clone()))
                    .map_err(|_| corrupt("directory_workspaces.name"))?;
                let holder = directory.read_by_name(&name).await?;
                if holder.is_some_and(|holder| holder.workspace_id != current.workspace_id) {
                    return Ok((refused(Refusal::NameInUse {}), Vec::new()));
                }
                name
            }
        };
        let description = match &request.description {
            FieldPatch::Unchanged {} => current.description.clone(),
            FieldPatch::Set { value } => Description::try_from(String::from(value.clone()))
                .map_err(|_| corrupt("directory_workspaces.description"))?,
            FieldPatch::Clear {} => Description::try_from(String::new())
                .map_err(|_| corrupt("directory_workspaces.description"))?,
        };
        let mut statements = vec![exact(
            "UPDATE directory_workspaces SET name=?,description=?,state=?,updated_at=? WHERE workspace_id=? AND state=?",
            vec![
                text(name.as_str()),
                text(description.as_str()),
                text(stored_state(state)),
                text(now.to_rfc3339()),
                text(&current.workspace_id),
                text(stored_state(current.state)),
            ],
        )];
        if state == WorkspaceState::Archived {
            statements.extend(
                self.supersede_pending_requests(
                    &current.workspace_id,
                    None,
                    SupersedeCause::WorkspaceArchived,
                    GovernanceActor::Person(caller.person()),
                    now,
                )
                .await?,
            );
        }
        // Which fields changed, never their private surroundings.
        let changed: Vec<&str> = [
            (request.name.is_some(), "name"),
            (
                !matches!(request.description, FieldPatch::Unchanged {}),
                "description",
            ),
            (request.target_state.is_some(), "state"),
        ]
        .into_iter()
        .filter_map(|(changed, field)| changed.then_some(field))
        .collect();
        statements.push(plan_governance_event(
            &self.execution.mint::<String>()?,
            &current.workspace_id,
            GovernanceActor::Person(caller.person()),
            GovernanceSubject::OrgWorkspaceSettings,
            GovernanceEventAction::OrgSettingsUpdated,
            &serde_json::json!({ "changed": changed, "state": stored_state(state) }),
            now,
        )?);
        let workspace = project(DirectoryWorkspace {
            workspace_id: current.workspace_id,
            name,
            description,
            state,
        });
        Ok((Reply::Updated { workspace }, statements))
    }
}
