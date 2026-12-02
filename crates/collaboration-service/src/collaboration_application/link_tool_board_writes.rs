//! The board's immediate area, project, deliverable and issue writes: each is one workspace
//! request under the caller's own request ID, or a fresh UUIDv7 from the injected clock (R11).
use switchboard_workspace_ports::link_tool_result::LinkToolOutput;
use switchboard_workspace_ports::work_item_write_tools::{
    DeliverableCreateArguments, IssueCreateArguments, IssueSetStatusArguments, IssueUpdateArguments,
};
use switchboard_workspace_ports::workspace_write_tools::{
    AreaArchiveArguments, AreaUpdateArguments, ProjectSetStatusArguments, ProjectUpdateArguments,
};

use super::LinkToolOperations;
use super::link_tool_requests::{
    area_archive_request, area_update_request, deliverable_create_request, issue_create_request,
    issue_set_status_request, issue_update_request, project_set_status_request,
    project_update_request,
};

impl LinkToolOperations {
    /// `area_update`: one immediate UpdateArea; an omitted description stays as it is.
    pub async fn update_area(&self, input: AreaUpdateArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            area_update_request(input, request_id)
        })
        .await
    }

    /// `area_archive`: one immediate ArchiveArea.
    pub async fn archive_area(&self, input: AreaArchiveArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            area_archive_request(input, request_id)
        })
        .await
    }

    /// `project_update`: one immediate UpdateProject; an omitted description stays as it is.
    pub async fn update_project(&self, input: ProjectUpdateArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            project_update_request(input, request_id)
        })
        .await
    }

    /// `project_set_status`: one immediate SetProjectStatus.
    pub async fn set_project_status(&self, input: ProjectSetStatusArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            project_set_status_request(input, request_id)
        })
        .await
    }

    /// `deliverable_create`: one immediate CreateDeliverable in a project.
    pub async fn create_deliverable(&self, input: DeliverableCreateArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            deliverable_create_request(input, request_id)
        })
        .await
    }

    /// `issue_create`: one immediate CreateIssue in a deliverable.
    pub async fn create_issue(&self, input: IssueCreateArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            issue_create_request(input, request_id)
        })
        .await
    }

    /// `issue_update`: one immediate UpdateIssue.
    pub async fn update_issue(&self, input: IssueUpdateArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            issue_update_request(input, request_id)
        })
        .await
    }

    /// `issue_set_status`: one immediate SetIssueStatus.
    pub async fn set_issue_status(&self, input: IssueSetStatusArguments) -> LinkToolOutput {
        let caller = input.caller_session_id.clone();
        let requested = input.request_id.clone();
        self.write(caller, requested, |request_id| {
            issue_set_status_request(input, request_id)
        })
        .await
    }
}
