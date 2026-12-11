//! Human workspace membership, Ask-to-Join and org workspace settings, owned by
//! Central (`workspace-collaboration/DEL-04`; `initiative/D92`, `D116`, `D119`,
//! `D123`). Every call runs under the organization turn: it checks its caller's
//! live authority, finds its operation in the 24-hour log, then plans and
//! commits once. The rows and caller it works on live in
//! `workspace_governance_store`.
mod join_request_endings;
mod join_requests;
mod lazy_expiry;
mod membership_requests;
mod membership_revocation_planner;
mod org_settings_requests;
mod replay;
mod session_approval_decisions;
mod session_approval_lifecycle;
mod session_approval_requests;

use crate::WorkspaceRuntime;
use crate::workspace_governance_store::membership_store;
use central_storage::{GuardedStatement, StoreFailure};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::workspace_membership::{
    MemberEventAction, MemberEventOrigin, MembershipAddedVia, MembershipGeneration, WorkspaceRole,
};
use workspace_rules::workspace_membership_machine::{MemberChangeRecord, MembershipCell};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// The rows that make a fresh workspace's creator its first Workspace
    /// Manager. Written in the create's own batch, never on its replay.
    pub(crate) fn plan_creator_membership(
        &self,
        workspace: &WorkspaceId,
        creator: &PersonId,
        now: Timestamp,
    ) -> Result<Vec<GuardedStatement>, StoreFailure> {
        let manager = WorkspaceRole::WorkspaceManager;
        let planned = self.plan_member_authority_write(
            None,
            workspace,
            creator,
            MembershipCell::Active {
                role: manager,
                generation: MembershipGeneration::FIRST,
                added_via: MembershipAddedVia::Creator,
            },
            creator,
            now,
        )?;
        let [member, logged] = planned.statements;
        Ok(vec![
            member,
            logged,
            membership_store::plan_member_event(
                &self.execution.mint::<String>()?,
                workspace,
                creator,
                creator,
                MemberChangeRecord {
                    action: MemberEventAction::Created,
                    origin: MemberEventOrigin::Creator,
                    prior_role: None,
                    new_role: Some(manager),
                },
                now,
            ),
        ])
    }
}

#[cfg(feature = "test-support")]
mod test_support {
    use crate::WorkspaceRuntime;
    use crate::workspace_governance_store::GovernanceCaller;
    use central_link_protocol::person_link_rpc::{
        UpdateOrgWorkspaceSettings, UpdateOrgWorkspaceSettingsReply, WorkspaceJoinRequestOp,
        WorkspaceJoinRequestReply, WorkspaceMembershipReply, WorkspaceMembershipRequest,
    };
    use central_storage::StoreFailure;
    use fleet_runtime_ports::{CentralStore, WorkspaceStores};
    use fleet_signin::{
        FleetPermission,
        authorization_floor_store::{read_organization_floor, read_person_floor},
    };
    use workspace_ids::PersonId;

    impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
        /// A governance caller for `person` with the given organization
        /// permissions, against the floors stored now.
        pub async fn governance_caller(
            &self,
            person: &PersonId,
            permissions: Vec<FleetPermission>,
            second_factor_fresh: bool,
        ) -> Result<GovernanceCaller, StoreFailure> {
            let host = self.execution.statement_host();
            let organization = self.execution.organization().clone();
            let organization_floor = read_organization_floor(host, organization.as_str())
                .await?
                .ok_or(StoreFailure::Unavailable)?;
            let person_floor = read_person_floor(host, organization.as_str(), person.as_str())
                .await?
                .ok_or(StoreFailure::Unavailable)?;
            Ok(GovernanceCaller::for_test(
                organization,
                person.clone(),
                permissions,
                second_factor_fresh,
                organization_floor,
                person_floor,
            ))
        }

        /// Create a workspace as `caller` through the person create path:
        /// a fresh create enrolls the creator in the same batch.
        pub async fn create_workspace_as(
            &self,
            caller: &GovernanceCaller,
            operation: &workspace_ids::RequestId,
            name: &str,
        ) -> Result<crate::OrganizationAdminResult, StoreFailure> {
            use fleet_runtime_ports::workspace_decode_error::corrupt;
            let _turn = self.execution.take_central_turn().await;
            let now = self.execution.now()?;
            let request = crate::person_request::CreateWorkspaceRequest {
                organization_id: caller.organization().clone(),
                operation_id: operation
                    .to_string()
                    .try_into()
                    .map_err(|_| corrupt("workspace.create.operation_id"))?,
                name: name
                    .to_owned()
                    .try_into()
                    .map_err(|_| corrupt("workspace.create.name"))?,
                description: String::new(),
            };
            crate::organization_workspace_plans::apply_workspace_create(
                self,
                caller.person(),
                &request,
                now,
                caller.floor_guards()?,
            )
            .await
        }

        /// One membership call under the organization turn, at the clock's now.
        pub async fn execute_workspace_membership(
            &self,
            caller: &GovernanceCaller,
            request: WorkspaceMembershipRequest,
        ) -> Result<WorkspaceMembershipReply, StoreFailure> {
            let _turn = self.execution.take_central_turn().await;
            let now = self.execution.now()?;
            self.execute_workspace_membership_held(caller, request, now)
                .await
        }

        /// One Ask-to-Join call under the organization turn, at the clock's now.
        pub async fn execute_workspace_join_request(
            &self,
            caller: &GovernanceCaller,
            op: WorkspaceJoinRequestOp,
        ) -> Result<WorkspaceJoinRequestReply, StoreFailure> {
            let _turn = self.execution.take_central_turn().await;
            let now = self.execution.now()?;
            self.execute_workspace_join_request_held(
                caller,
                op,
                now,
                crate::governance_list_turn::ListTurn::Held,
            )
            .await
        }

        /// One Mac owner session approval call under the organization turn.
        pub async fn execute_person_session_approval(
            &self,
            caller: &GovernanceCaller,
            op: central_link_protocol::person_link_rpc::PersonSessionApprovalOp,
        ) -> Result<central_link_protocol::person_link_rpc::PersonSessionApprovalReply, StoreFailure>
        {
            let _turn = self.execution.take_central_turn().await;
            let now = self.execution.now()?;
            self.execute_person_session_approval_held(
                caller,
                op,
                now,
                crate::governance_list_turn::ListTurn::Held,
            )
            .await
        }

        /// One machine session approval call under the organization turn.
        pub async fn execute_session_action_approval(
            &self,
            machine: &crate::ValidatedMachineConnection,
            op: central_link_protocol::session_action_approval_rpc::SessionActionApprovalOp,
        ) -> Result<
            central_link_protocol::session_action_approval_rpc::SessionActionApprovalReply,
            StoreFailure,
        > {
            let _turn = self.execution.take_central_turn().await;
            let now = self.execution.now()?;
            self.execute_session_action_approval_held(machine, op, now)
                .await
        }

        /// One org settings update under the organization turn, at the clock's now.
        pub async fn execute_org_workspace_settings(
            &self,
            caller: &GovernanceCaller,
            request: UpdateOrgWorkspaceSettings,
        ) -> Result<UpdateOrgWorkspaceSettingsReply, StoreFailure> {
            let _turn = self.execution.take_central_turn().await;
            let now = self.execution.now()?;
            self.execute_org_workspace_settings_held(caller, request, now)
                .await
        }
    }
}
