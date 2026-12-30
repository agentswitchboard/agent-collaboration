//! Which workspaces a signed-in person may see and act in
//! (`data-and-access-spec` DA-R1, DA-R2; `initiative/D123`). Seeing a
//! workspace's directory entry can come from an organization permission;
//! anything inside a workspace needs an active membership whose role grants the
//! concrete `WorkspacePermission`.
use super::membership_store::{read_membership, read_person_memberships};
use central_storage::StoreFailure;
use fleet_runtime_ports::CentralStore;
use fleet_signin::FleetPermission;
use std::collections::{BTreeMap, BTreeSet};
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::workspace_membership::{
    MembershipGeneration, WorkspacePermission, WorkspaceRole,
};

/// Organization permissions that show every workspace's directory entry and
/// every machine allowance, joined or not. Neither grants anything inside an
/// unjoined workspace (DA-R2).
pub(crate) fn discovers_all_workspaces(permits: impl Fn(FleetPermission) -> bool) -> bool {
    permits(FleetPermission::DiscoverWorkspaces) || permits(FleetPermission::JoinAnyWorkspace)
}

/// The workspaces one person is an active member of, with their roles.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ActiveWorkspaces(BTreeMap<WorkspaceId, WorkspaceRole>);

impl ActiveWorkspaces {
    /// Read from the person's stored memberships; every row is decoded, so a
    /// damaged one fails as corrupt rather than hiding a workspace.
    pub(crate) async fn read(
        host: &impl CentralStore,
        organization: &str,
        person: &PersonId,
    ) -> Result<Self, StoreFailure> {
        Ok(Self(
            read_person_memberships(host, organization, person)
                .await?
                .into_iter()
                .filter(|row| row.is_active())
                .map(|row| (row.workspace_id, row.role))
                .collect(),
        ))
    }

    pub(crate) fn role(&self, workspace: &WorkspaceId) -> Option<WorkspaceRole> {
        self.0.get(workspace).copied()
    }

    pub(crate) fn permits(&self, workspace: &WorkspaceId, permission: WorkspacePermission) -> bool {
        self.role(workspace)
            .is_some_and(|role| role.permissions().contains(permission))
    }

    /// The active workspaces whose role grants `permission`.
    pub(crate) fn holding(&self, permission: WorkspacePermission) -> BTreeSet<WorkspaceId> {
        self.0
            .iter()
            .filter(|(_, role)| role.permissions().contains(permission))
            .map(|(workspace, _)| workspace.clone())
            .collect()
    }

    /// Active workspaces after `after`, in workspace order.
    pub(crate) fn after<'set>(
        &'set self,
        after: Option<&'set WorkspaceId>,
    ) -> impl Iterator<Item = &'set WorkspaceId> + 'set {
        self.0
            .keys()
            .filter(move |workspace| after.is_none_or(|after| *workspace > after))
    }
}

/// Test support: the active workspaces and roles a person's workspace access
/// reads, through [`ActiveWorkspaces::read`] itself, so a host test observes
/// the exact `corrupt(...)` a damaged stored row raises (DA-V6).
#[cfg(feature = "test-support")]
pub async fn read_active_workspace_roles(
    host: &impl CentralStore,
    organization: &str,
    person: &PersonId,
) -> Result<Vec<(WorkspaceId, WorkspaceRole)>, StoreFailure> {
    Ok(ActiveWorkspaces::read(host, organization, person)
        .await?
        .0
        .into_iter()
        .collect())
}

/// The person's active role in one workspace, if they hold one.
pub(crate) async fn active_role(
    host: &impl CentralStore,
    organization: &str,
    workspace: &WorkspaceId,
    person: &PersonId,
) -> Result<Option<WorkspaceRole>, StoreFailure> {
    Ok(read_membership(host, organization, workspace, person)
        .await?
        .filter(|row| row.is_active())
        .map(|row| row.role))
}

/// Whether the person's active role in `workspace` grants `permission`.
pub(crate) async fn holds_workspace_permission(
    host: &impl CentralStore,
    organization: &str,
    workspace: &WorkspaceId,
    person: &PersonId,
    permission: WorkspacePermission,
) -> Result<bool, StoreFailure> {
    Ok(active_role(host, organization, workspace, person)
        .await?
        .is_some_and(|role| role.permissions().contains(permission)))
}

/// The generation of the person's active membership in `workspace` when its
/// role grants `permission`; a removed, re-added or demoted membership answers
/// with a different generation or none.
pub(crate) async fn active_generation_granting(
    host: &impl CentralStore,
    organization: &str,
    workspace: &WorkspaceId,
    person: &PersonId,
    permission: WorkspacePermission,
) -> Result<Option<MembershipGeneration>, StoreFailure> {
    Ok(granting_generation(
        read_membership(host, organization, workspace, person).await?,
        permission,
    ))
}

fn granting_generation(
    row: Option<super::membership_store::MemberRow>,
    permission: WorkspacePermission,
) -> Option<MembershipGeneration> {
    row.filter(|row| row.is_active() && row.role.permissions().contains(permission))
        .map(|row| row.generation)
}

pub struct CentralApprovalGrantor;

impl<T: fleet_approvals::ApprovalStoreTransaction> fleet_approvals::ApprovalGrantorStanding<T>
    for CentralApprovalGrantor
{
    async fn standing(
        &self,
        loan: &mut T,
        workspace: &WorkspaceId,
        person: &PersonId,
    ) -> Result<Option<fleet_approvals::LeaseStanding>, StoreFailure> {
        use super::membership_store::{decode_membership, membership_lookup};
        use fleet_signin::{
            authorization_floor_store as floors,
            person_proof::{OrganizationFloorState, PersonFloorState},
        };
        let org = loan.organization_id().clone();
        let rows = loan
            .read_approval_statement(membership_lookup(org.as_str(), workspace, person))
            .await?;
        let Some(membership) = granting_generation(
            decode_membership(&rows)?,
            WorkspacePermission::ApproveToolCalls,
        ) else {
            return Ok(None);
        };
        let Some(cells) = rows.rows.first() else {
            return Ok(None);
        };
        let field = "workspace_auth_epoch";
        let central_storage::SqlValue::Integer(value) =
            fleet_runtime_ports::stored_values::column(&rows, cells, field)?
        else {
            return Err(fleet_runtime_ports::workspace_decode_error::corrupt(field));
        };
        let workspace_auth_epoch = u64::try_from(value.get())
            .ok()
            .and_then(std::num::NonZeroU64::new)
            .ok_or_else(|| fleet_runtime_ports::workspace_decode_error::corrupt(field))?;
        let org_rows = loan
            .read_approval_statement(floors::organization_floor_statement(org.as_str()))
            .await?;
        let person_rows = loan
            .read_approval_statement(floors::person_floor_statement(
                org.as_str(),
                person.as_str(),
            ))
            .await?;
        let organization = floors::decode_organization_floor(&org_rows, org.as_str())?;
        let individual = floors::decode_person_floor(&person_rows, org.as_str(), person.as_str())?;
        Ok(organization.zip(individual).and_then(|(org, individual)| {
            (org.state == OrganizationFloorState::Active
                && individual.state == PersonFloorState::Active)
                .then_some(fleet_approvals::LeaseStanding {
                    organization: org.revision,
                    person: individual.revision,
                    membership,
                    workspace_auth_epoch,
                })
        }))
    }
}
