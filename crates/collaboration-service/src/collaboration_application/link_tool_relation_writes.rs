//! The board's immediate role, dependency, backlog and reference writes: each is one workspace
//! request under the caller's own request ID, or a fresh UUIDv7 from the injected clock (R11).
use switchboard_workspace_ports::backlog_write_tools::{
    BacklogAddArguments, BacklogCloseArguments, BacklogRemoveArguments, BacklogUpdateArguments,
};
use switchboard_workspace_ports::dependency_write_tools::{
    DependencyAddArguments, DependencyRemoveArguments,
};
use switchboard_workspace_ports::link_tool_result::LinkToolOutput;
use switchboard_workspace_ports::reference_write_tools::{
    ReferenceAddArguments, ReferenceLinkAddArguments, ReferenceLinkRemoveArguments,
    ReferenceRemoveArguments,
};
use switchboard_workspace_ports::role_write_tools::{
    RoleDeliverableGrantArguments, RoleDeliverableReleaseArguments, RoleProjectGrantArguments,
    RoleProjectReleaseArguments,
};

use super::LinkToolOperations;
use super::link_tool_requests::{
    backlog_add_request, backlog_close_request, backlog_remove_request, backlog_update_request,
    dependency_add_request, dependency_remove_request, reference_add_request,
    reference_link_add_request, reference_link_remove_request, reference_remove_request,
    role_deliverable_grant_request, role_deliverable_release_request, role_project_grant_request,
    role_project_release_request,
};

impl LinkToolOperations {
    /// `role_project_grant`: one immediate GrantProjectRole.
    pub async fn grant_project_role(&self, input: RoleProjectGrantArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            role_project_grant_request(input, request_id)
        })
        .await
    }

    /// `role_project_release`: one immediate ReleaseProjectRole.
    pub async fn release_project_role(&self, input: RoleProjectReleaseArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            role_project_release_request(input, request_id)
        })
        .await
    }

    /// `role_deliverable_grant`: one immediate GrantDeliverableRole.
    pub async fn grant_deliverable_role(
        &self,
        input: RoleDeliverableGrantArguments,
    ) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            role_deliverable_grant_request(input, request_id)
        })
        .await
    }

    /// `role_deliverable_release`: one immediate ReleaseDeliverableRole.
    pub async fn release_deliverable_role(
        &self,
        input: RoleDeliverableReleaseArguments,
    ) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            role_deliverable_release_request(input, request_id)
        })
        .await
    }

    /// `dependency_add`: one immediate AddDependency.
    pub async fn add_dependency(&self, input: DependencyAddArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            dependency_add_request(input, request_id)
        })
        .await
    }

    /// `dependency_remove`: one immediate RemoveDependency.
    pub async fn remove_dependency(&self, input: DependencyRemoveArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            dependency_remove_request(input, request_id)
        })
        .await
    }

    /// `backlog_add`: one immediate AddBacklogItem.
    pub async fn add_backlog_item(&self, input: BacklogAddArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            backlog_add_request(input, request_id)
        })
        .await
    }

    /// `backlog_update`: one immediate UpdateBacklogItem.
    pub async fn update_backlog_item(&self, input: BacklogUpdateArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            backlog_update_request(input, request_id)
        })
        .await
    }

    /// `backlog_remove`: one immediate RemoveBacklogItem.
    pub async fn remove_backlog_item(&self, input: BacklogRemoveArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            backlog_remove_request(input, request_id)
        })
        .await
    }

    /// `backlog_close`: one immediate CloseBacklogItem.
    pub async fn close_backlog_item(&self, input: BacklogCloseArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            backlog_close_request(input, request_id)
        })
        .await
    }

    /// `reference_add`: one immediate AddReference.
    pub async fn add_reference(&self, input: ReferenceAddArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            reference_add_request(input, request_id)
        })
        .await
    }

    /// `reference_remove`: one immediate RemoveReference.
    pub async fn remove_reference(&self, input: ReferenceRemoveArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            reference_remove_request(input, request_id)
        })
        .await
    }

    /// `reference_link_add`: one immediate AddLink.
    pub async fn add_reference_link(&self, input: ReferenceLinkAddArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            reference_link_add_request(input, request_id)
        })
        .await
    }

    /// `reference_link_remove`: one immediate RemoveLink.
    pub async fn remove_reference_link(
        &self,
        input: ReferenceLinkRemoveArguments,
    ) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            reference_link_remove_request(input, request_id)
        })
        .await
    }
}
