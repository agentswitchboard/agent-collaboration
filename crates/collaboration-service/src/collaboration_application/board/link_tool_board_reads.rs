//! Board reads preserve Central's query scope and use the same admission as thread reads.
use super::LinkToolOperations;
use central_tool_port::{ItemRef, ListQuery, WorkspaceOperation, WorkspaceRequest};
use switchboard_workspace_ports::link_tool_result::LinkToolOutput;
use switchboard_workspace_ports::workspace_list_tools::{
    BacklogListArguments, BoardSearchArguments, DeliverableListArguments, InitiativeListArguments,
    InitiativeShowArguments, IssueListArguments, ListCursor, PageLimit, ProjectListArguments,
    ReferenceDirection, ReferenceListArguments, RoleListArguments, ThreadMembersListArguments,
    WorkItemScope,
};
use switchboard_workspace_ports::workspace_tools::{SessionId, WorkspaceId};

impl LinkToolOperations {
    async fn board_page(
        &self,
        caller: SessionId,
        workspace_id: WorkspaceId,
        query: ListQuery,
        cursor: ListCursor,
        limit: PageLimit,
    ) -> LinkToolOutput {
        self.workspace(
            caller,
            WorkspaceRequest {
                workspace_id: Some(workspace_id),
                request_id: None,
                operation: WorkspaceOperation::List {
                    query,
                    cursor,
                    limit,
                },
            },
        )
        .await
    }

    pub async fn list_projects(&self, input: ProjectListArguments) -> LinkToolOutput {
        let query = ListQuery::Projects {
            area_id: input.area_id,
        };
        self.board_page(
            input.caller_session_id,
            input.workspace_id,
            query,
            input.cursor,
            input.limit,
        )
        .await
    }

    pub async fn list_deliverables(&self, input: DeliverableListArguments) -> LinkToolOutput {
        let query = ListQuery::Deliverables {
            project_id: input.project_id,
        };
        self.board_page(
            input.caller_session_id,
            input.workspace_id,
            query,
            input.cursor,
            input.limit,
        )
        .await
    }

    pub async fn list_issues(&self, input: IssueListArguments) -> LinkToolOutput {
        let query = match input.scope {
            WorkItemScope::Project { project_id } => ListQuery::ProjectIssues { project_id },
            WorkItemScope::Deliverable { deliverable_id } => ListQuery::Issues { deliverable_id },
        };
        self.board_page(
            input.caller_session_id,
            input.workspace_id,
            query,
            input.cursor,
            input.limit,
        )
        .await
    }

    pub async fn list_roles(&self, input: RoleListArguments) -> LinkToolOutput {
        let query = match input.scope {
            WorkItemScope::Project { project_id } => ListQuery::ProjectRoles {
                project_id,
                include_ended: input.include_ended,
            },
            WorkItemScope::Deliverable { deliverable_id } => ListQuery::DeliverableRoles {
                deliverable_id,
                include_ended: input.include_ended,
            },
        };
        self.board_page(
            input.caller_session_id,
            input.workspace_id,
            query,
            input.cursor,
            input.limit,
        )
        .await
    }

    pub async fn list_backlog(&self, input: BacklogListArguments) -> LinkToolOutput {
        let query = ListQuery::Backlog {
            area_id: input.area_id,
        };
        self.board_page(
            input.caller_session_id,
            input.workspace_id,
            query,
            input.cursor,
            input.limit,
        )
        .await
    }

    pub async fn list_thread_members(&self, input: ThreadMembersListArguments) -> LinkToolOutput {
        let query = ListQuery::ThreadMembers {
            thread_id: input.thread_id,
            include_left: input.include_left,
        };
        self.board_page(
            input.caller_session_id,
            input.workspace_id,
            query,
            input.cursor,
            input.limit,
        )
        .await
    }

    pub async fn list_references(&self, input: ReferenceListArguments) -> LinkToolOutput {
        let query = match input.direction {
            ReferenceDirection::To => ListQuery::ReferencesTo { item: input.item },
            ReferenceDirection::From => ListQuery::ReferencesFrom { item: input.item },
            ReferenceDirection::Links => ListQuery::Links { item: input.item },
        };
        self.board_page(
            input.caller_session_id,
            input.workspace_id,
            query,
            input.cursor,
            input.limit,
        )
        .await
    }

    pub async fn search_board(&self, input: BoardSearchArguments) -> LinkToolOutput {
        let query = ListQuery::SearchItems {
            text: input.text,
            item_kind: input.item_kind,
            include_archived: input.include_archived,
        };
        self.board_page(
            input.caller_session_id,
            input.workspace_id,
            query,
            input.cursor,
            input.limit,
        )
        .await
    }

    pub async fn list_initiatives(&self, input: InitiativeListArguments) -> LinkToolOutput {
        let query = ListQuery::Initiatives;
        self.board_page(
            input.caller_session_id,
            input.workspace_id,
            query,
            input.cursor,
            input.limit,
        )
        .await
    }

    pub async fn show_initiative(&self, input: InitiativeShowArguments) -> LinkToolOutput {
        self.workspace(
            input.caller_session_id,
            WorkspaceRequest {
                workspace_id: Some(input.workspace_id),
                request_id: None,
                operation: WorkspaceOperation::Show {
                    item: ItemRef::Initiative(input.initiative_id),
                },
            },
        )
        .await
    }
}
