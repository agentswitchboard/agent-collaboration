use super::{
    Arc, CancellationToken, LinkState, Router, TaskTracker, TokioWorkspaceHost, WorkspaceLink, any,
    person_socket, upgrade_link,
};
impl WorkspaceLink {
    pub fn new(host: Arc<TokioWorkspaceHost>) -> Self {
        let stop = CancellationToken::new();
        let tasks = TaskTracker::new();
        host.push_registry
            .bind_link_tasks(tasks.clone(), stop.clone());
        Self {
            state: Arc::new(LinkState { host, stop, tasks }),
        }
    }

    /// Every method reaches the handlers, so the shared checks decide the
    /// refusal status (405 or 426) in the same order as the Worker front door.
    pub fn router(&self) -> Router {
        Router::new()
            .route("/v1/organizations/{organization}/link", any(upgrade_link))
            .route(
                "/v1/organizations/{organization}/ws/web",
                any(person_socket::upgrade_web),
            )
            .route(
                "/v1/organizations/{organization}/ws/cli",
                any(person_socket::upgrade_cli),
            )
            .with_state(self.state.clone())
    }

    pub fn begin_shutdown(&self) {
        self.state.stop.cancel();
    }

    /// Call after the listener has drained HTTP admission handlers.
    pub async fn shutdown(&self) {
        self.begin_shutdown();
        self.state.tasks.close();
        self.state.tasks.wait().await;
    }
}

impl Drop for WorkspaceLink {
    fn drop(&mut self) {
        self.begin_shutdown();
    }
}
