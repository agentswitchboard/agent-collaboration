//! Directory reads and creation for signed-in Person callers.
use crate::{
    AdminRefusal, OrganizationAdminResult, WorkspaceRuntime,
    organization_workspace_plans::apply_workspace_create,
    person_request::CreateWorkspaceRequest,
    workspace_governance_store::join_request_store::{JoinRequestScope, read_pending},
    workspace_governance_store::workspace_access::{
        ActiveWorkspaces, active_role, discovers_all_workspaces,
    },
};
use central_link_protocol::person_link_rpc::{
    CallerWorkspaceMembership, CreateOrganizationWorkspace, CreateOrganizationWorkspaceRefusal,
    CreateOrganizationWorkspaceResult, ListOrganizationWorkspaces, LookupOrganizationWorkspace,
    LookupOrganizationWorkspaceResult, OrganizationReadRefusal, OrganizationWorkspace,
    OrganizationWorkspaceListEntry, OrganizationWorkspacePage, OrganizationWorkspaceState,
};
use central_person_link::PersonSocketAttachment;
use central_storage::StoreFailure;
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{organization_guard, person_guard},
    person_proof::{OrganizationFloor, PersonFloor, SECOND_FACTOR_WINDOW_SECONDS},
};
use std::collections::BTreeSet;

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn create_workspace_on_person_link(
        &self,
        connection: &PersonSocketAttachment,
        request: CreateOrganizationWorkspace,
        now: workspace_model::Timestamp,
        organization: &OrganizationFloor,
        person: &PersonFloor,
    ) -> Result<CreateOrganizationWorkspaceResult, StoreFailure> {
        use CreateOrganizationWorkspaceRefusal as Refusal;
        use CreateOrganizationWorkspaceResult::{Created, Refused};
        if !connection.permits(FleetPermission::CreateWorkspace) {
            return Ok(Refused {
                reason: Refusal::NotPermitted {},
            });
        }
        if !connection.has_fresh_second_factor(now.timestamp_millis()) {
            let within_seconds = u32::try_from(SECOND_FACTOR_WINDOW_SECONDS)
                .ok()
                .and_then(std::num::NonZeroU32::new)
                .ok_or(StoreFailure::Unavailable)?;
            return Ok(Refused {
                reason: Refusal::SecondFactorRequired { within_seconds },
            });
        }
        let organization_id = connection.organization().as_str();
        let statements = vec![
            organization_guard(organization_id, organization)?,
            person_guard(organization_id, connection.person().as_str(), person)?,
        ];
        let request = CreateWorkspaceRequest {
            organization_id: connection.organization().clone(),
            operation_id: String::from(request.operation_id)
                .try_into()
                .map_err(|_| corrupt("workspace.create.operation_id"))?,
            name: String::from(request.name)
                .try_into()
                .map_err(|_| corrupt("workspace.create.name"))?,
            description: request.description.into(),
        };
        match apply_workspace_create(self, connection.person(), &request, now, statements).await? {
            OrganizationAdminResult::Applied { workspace } => Ok(Created {
                workspace: project_workspace(workspace)?,
            }),
            OrganizationAdminResult::Refused {
                reason: AdminRefusal::NameInUse,
            } => Ok(Refused {
                reason: Refusal::NameInUse {},
            }),
            OrganizationAdminResult::Refused {
                reason: AdminRefusal::Conflict,
            } => Ok(Refused {
                reason: Refusal::Conflict {},
            }),
            OrganizationAdminResult::Refused { .. } => Err(corrupt("workspace.create.result")),
        }
    }

    pub(super) async fn lookup_workspace_on_person_link(
        &self,
        connection: &PersonSocketAttachment,
        request: LookupOrganizationWorkspace,
    ) -> Result<LookupOrganizationWorkspaceResult, StoreFailure> {
        use LookupOrganizationWorkspaceResult::{Absent, Found, Refused};
        if !connection.permits(FleetPermission::ViewOrganization) {
            return Ok(Refused {
                reason: OrganizationReadRefusal::NotPermitted {},
            });
        }
        // A workspace the caller may not see answers exactly like a missing one.
        if !discovers_all_workspaces(|permission| connection.permits(permission))
            && active_role(
                self.execution.statement_host(),
                connection.organization().as_str(),
                &request.workspace_id,
                connection.person(),
            )
            .await?
            .is_none()
        {
            return Ok(Absent {});
        }
        Ok(
            match self
                .find_organization_workspace(&request.workspace_id)
                .await?
            {
                Some(workspace) => Found {
                    workspace: project_workspace(workspace)?,
                },
                None => Absent {},
            },
        )
    }

    /// One page of the workspaces the caller may see, each badged with the
    /// caller's membership. A caller who cannot discover every workspace pages
    /// through their active ones, so hidden workspaces never shape a page or
    /// its cursor.
    pub(super) async fn read_person_workspace_page(
        &self,
        connection: &PersonSocketAttachment,
        request: ListOrganizationWorkspaces,
    ) -> Result<OrganizationWorkspacePage, StoreFailure> {
        let joined = ActiveWorkspaces::read(
            self.execution.statement_host(),
            connection.organization().as_str(),
            connection.person(),
        )
        .await?;
        // Requests at or past their expiry are not live, whether or not a turn
        // has recorded the expiry yet.
        let now = self.execution.now()?;
        let pending: BTreeSet<_> = read_pending(
            self.execution.statement_host(),
            &JoinRequestScope::Requester(connection.person()),
        )
        .await?
        .into_iter()
        .filter(|request| !request.is_due(now))
        .map(|request| request.workspace_id)
        .collect();
        let entry = |workspace: OrganizationWorkspace| OrganizationWorkspaceListEntry {
            caller_membership: CallerWorkspaceMembership::for_caller(
                joined.role(&workspace.workspace_id),
                pending.contains(&workspace.workspace_id),
            ),
            workspace,
        };
        if discovers_all_workspaces(|permission| connection.permits(permission)) {
            let after = request
                .after
                .map(|cursor| message_board::WorkspaceId::try_from(String::from(cursor)))
                .transpose()
                .map_err(|_| corrupt("directory_workspaces.workspace_id"))?;
            let page = self
                .list_organization_workspaces(after.as_ref(), request.limit.into())
                .await?;
            let skipped = page.skipped;
            if skipped.count() > 0 {
                self.execution
                    .observe(fleet_contracts::CentralObservation::UnreadableStoredRows {
                        list: fleet_contracts::StoredList::Workspaces,
                        skipped,
                    });
            }
            return Ok(OrganizationWorkspacePage {
                next: page.next.map(project_workspace_id).transpose()?,
                workspaces: page
                    .workspaces
                    .into_iter()
                    .map(|workspace| project_workspace(workspace).map(entry))
                    .collect::<Result<_, StoreFailure>>()?,
            });
        }
        let limit = usize::from(u16::from(request.limit));
        let mut skipped = fleet_runtime_ports::SkippedStoredRows::default();
        let mut workspaces = Vec::new();
        for workspace_id in joined.after(request.after.as_ref()).take(limit + 1) {
            // Membership references the directory, so a joined workspace exists.
            let projected = self
                .find_organization_workspace(workspace_id)
                .await
                .and_then(|row| row.ok_or_else(|| corrupt("workspace_members.workspace_id")))
                .and_then(project_workspace);
            if let Some(workspace) = skipped.readable(workspace_id.as_str(), projected)? {
                workspaces.push(entry(workspace));
            }
        }
        if skipped.count() > 0 {
            self.execution
                .observe(fleet_contracts::CentralObservation::UnreadableStoredRows {
                    list: fleet_contracts::StoredList::Workspaces,
                    skipped,
                });
        }
        let has_more = workspaces.len() > limit;
        workspaces.truncate(limit);
        Ok(OrganizationWorkspacePage {
            next: workspaces
                .last()
                .filter(|_| has_more)
                .map(|entry| entry.workspace.workspace_id.clone()),
            workspaces,
        })
    }
}

fn project_workspace_id(
    id: message_board::WorkspaceId,
) -> Result<workspace_ids::WorkspaceId, StoreFailure> {
    workspace_ids::WorkspaceId::try_from(String::from(id))
        .map_err(|_| corrupt("directory_workspaces.workspace_id"))
}

fn project_workspace(
    workspace: fleet_contracts::WorkspaceView,
) -> Result<OrganizationWorkspace, StoreFailure> {
    Ok(OrganizationWorkspace {
        workspace_id: project_workspace_id(workspace.workspace_id)?,
        name: workspace_model::ResourceName::try_from(String::from(workspace.name))
            .map_err(|_| corrupt("directory_workspaces.name"))?,
        description: workspace_model::Description::try_from(String::from(workspace.description))
            .map_err(|_| corrupt("directory_workspaces.description"))?,
        state: match workspace.state {
            message_board::WorkspaceState::Active => OrganizationWorkspaceState::Active,
            message_board::WorkspaceState::Archiving => OrganizationWorkspaceState::Archiving,
            message_board::WorkspaceState::Archived => OrganizationWorkspaceState::Archived,
        },
    })
}
