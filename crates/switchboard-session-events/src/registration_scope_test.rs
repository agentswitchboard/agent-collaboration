#[derive(Default)]
pub(crate) struct StubRegistrationScopeLookup;
impl crate::SessionRegistrationScopeLookup for StubRegistrationScopeLookup {
    fn lookup_registered_scope<'a>(
        &'a self,
        _: &'a workspace_ids::SessionId,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Option<(workspace_ids::CentralSessionId, workspace_ids::WorkspaceId)>,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async { None })
    }
}
#[derive(Default)]
pub(crate) struct GateableRegistrationScopeLookup {
    gate: tokio::sync::Mutex<()>,
    scope: Option<(
        workspace_ids::SessionId,
        workspace_ids::CentralSessionId,
        workspace_ids::WorkspaceId,
    )>,
}
impl GateableRegistrationScopeLookup {
    pub(crate) fn registered(session: &str, central: &str, workspace: &str) -> Self {
        Self {
            gate: tokio::sync::Mutex::new(()),
            scope: Some((
                session.parse().unwrap(),
                central.parse().unwrap(),
                workspace.parse().unwrap(),
            )),
        }
    }
    pub(crate) async fn hold_lookup(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.gate.lock().await
    }
}
impl crate::SessionRegistrationScopeLookup for GateableRegistrationScopeLookup {
    fn lookup_registered_scope<'a>(
        &'a self,
        id: &'a workspace_ids::SessionId,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Option<(workspace_ids::CentralSessionId, workspace_ids::WorkspaceId)>,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let _held = self.gate.lock().await;
            let (session, central, workspace) = self.scope.as_ref()?;
            (session == id).then(|| (central.clone(), workspace.clone()))
        })
    }
}
