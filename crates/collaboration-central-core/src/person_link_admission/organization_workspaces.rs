//! Directory reads and creation for signed-in Person callers.
use crate::{
    AdminRefusal, OrganizationAdminResult, WorkspaceRuntime,
    organization_workspace_plans::apply_workspace_create, person_request::CreateWorkspaceRequest,
};
use central_link_protocol::person_link_rpc::{
    CreateOrganizationWorkspace, CreateOrganizationWorkspaceRefusal,
    CreateOrganizationWorkspaceResult, ListOrganizationWorkspaces, LookupOrganizationWorkspace,
    LookupOrganizationWorkspaceResult, OrganizationReadRefusal, OrganizationWorkspace,
    OrganizationWorkspacePage, OrganizationWorkspaceState,
};
use central_person_link::PersonSocketAttachment;
use central_storage::StoreFailure;
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{organization_guard, person_guard},
    person_proof::{OrganizationFloor, PersonFloor, SECOND_FACTOR_WINDOW_SECONDS},
};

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

    pub(super) async fn read_person_workspace_page(
        &self,
        request: ListOrganizationWorkspaces,
    ) -> Result<OrganizationWorkspacePage, StoreFailure> {
        let after = request
            .after
            .map(|cursor| message_board::WorkspaceId::try_from(String::from(cursor)))
            .transpose()
            .map_err(|_| corrupt("directory_workspaces.workspace_id"))?;
        let page = self
            .list_organization_workspaces(after.as_ref(), request.limit.into())
            .await?;
        Ok(OrganizationWorkspacePage {
            next: page.next.map(project_workspace_id).transpose()?,
            workspaces: page
                .workspaces
                .into_iter()
                .map(project_workspace)
                .collect::<Result<_, StoreFailure>>()?,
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
