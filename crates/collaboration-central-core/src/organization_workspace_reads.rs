//! Reads of the organization's workspace directory for the person link.
use crate::WorkspaceRuntime;
use central_storage::StoreFailure;
use fleet_contracts::WorkspaceDirectory;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_workspace_directory::CentralWorkspaceDirectory;

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    pub(crate) async fn find_organization_workspace(
        &self,
        workspace: &workspace_ids::WorkspaceId,
    ) -> Result<Option<fleet_contracts::WorkspaceView>, StoreFailure> {
        let directory = CentralWorkspaceDirectory::new(self.execution.statement_host());
        directory
            .read_by_id(workspace)
            .await?
            .map(|row| directory.workspace_view(row))
            .transpose()
    }

    pub(crate) async fn list_organization_workspaces(
        &self,
        after: Option<&message_board::WorkspaceId>,
        limit: u16,
    ) -> Result<fleet_workspace_directory::WorkspaceDirectoryPage, StoreFailure> {
        CentralWorkspaceDirectory::new(self.execution.statement_host())
            .read_workspace_page(after, limit)
            .await
    }
}
