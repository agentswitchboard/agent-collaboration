use super::{
    Arc, ConversationOperationFailure, ConversationOperationSubmission, EndpointRef,
    ExternalProviderSupervisor, OperationId, ProviderConversationFuture, SessionRef, SessionStore,
};
use crate::session_authority::ProviderLaunchRegistration;
use collaboration_protocol::{ConversationCreateRequest, ProviderSettingsFailure};
use futures_util::future::BoxFuture;
use switchboard_session_store_contracts::ProviderSessionRecord;
pub trait FullAccessGuardPort: Send + Sync {
    fn registration_required(&self) -> bool;
    fn check_session_control_target<'a>(
        &'a self,
        operation: &'a OperationId,
        target: &'a SessionRef,
    ) -> BoxFuture<'a, Result<(), ConversationOperationFailure>>;
    fn use_elevation_approval<'a>(
        &'a self,
        target: &'a SessionRef,
        approval_id: &'a workspace_ids::SessionApprovalId,
        mode: &'a str,
    ) -> BoxFuture<'a, Result<(), ProviderSettingsFailure>>;
    fn use_create_approval<'a>(
        &'a self,
        request: &'a ConversationCreateRequest,
        workspace: Option<&'a workspace_ids::WorkspaceId>,
        mode: &'a str,
    ) -> BoxFuture<'a, Result<(), ConversationOperationFailure>>;
}
pub trait SessionTitleSinkPort: Send + Sync {
    fn publish<'a>(
        &'a self,
        target: &'a SessionRef,
        title: &'a str,
    ) -> BoxFuture<'a, Result<(), String>>;
}
pub type BuildRecord = Box<dyn FnOnce(SessionRef, i64) -> ProviderSessionRecord + Send>;
pub trait PreparedStart: Send + Sync {
    fn workspace_id(&self) -> &workspace_ids::WorkspaceId;
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the typed operation failure at the controller boundary"
    )]
    fn check_reuse(&self, operation: OperationId) -> Result<(), ConversationOperationFailure>;
    fn with_record(self: Box<Self>, record: BuildRecord) -> ProviderLaunchRegistration;
}
/// The composition root retains this capability separately from untrusted callers.
#[derive(Clone)]
pub struct StartIntake(pub(super) ExternalProviderSupervisor);
impl StartIntake {
    pub fn submit(
        &self,
        request: ConversationCreateRequest,
        start: Box<dyn PreparedStart>,
    ) -> ProviderConversationFuture<'static, ConversationOperationSubmission> {
        self.0.create_provider(request, Some(start))
    }
}
impl ExternalProviderSupervisor {
    pub fn publish_router_title<'a>(
        &'a self,
        target: &'a SessionRef,
        title: &'a str,
    ) -> BoxFuture<'a, Result<(), String>> {
        self.inner.titles.publish(target, title)
    }
    pub fn schedule_store(&self) -> &Arc<dyn SessionStore> {
        &self.inner.store
    }
    pub fn dispatch_eligibility(
        &self,
        endpoint: &EndpointRef,
    ) -> tokio::sync::watch::Receiver<u64> {
        self.inner
            .uncertainty
            .slot(endpoint)
            .subscribe_eligibility()
    }
    pub fn install_approval_hooks(&self) {
        for entry in self.inner.endpoints.values() {
            entry.install_attachment(|hooks| {
                hooks.approval_hook = Some(Arc::new(|door| (door.install_approval)(&door.owners)))
            });
        }
    }
    pub fn endpoint_for_provider(
        &self,
        provider: collaboration_protocol::ProviderKind,
    ) -> Option<EndpointRef> {
        self.inner
            .endpoints
            .iter()
            .find(|(_, entry)| entry.identity.runtime.provider == provider)
            .map(|(endpoint, _)| endpoint.clone())
    }
    pub fn schedule_targets(
        &self,
        id: collaboration_protocol::SessionId,
    ) -> impl Iterator<Item = SessionRef> + '_ {
        self.inner
            .endpoints
            .iter()
            .filter(|(_, entry)| entry.is_active())
            .map(move |(endpoint, _)| SessionRef {
                endpoint: endpoint.clone(),
                session_id: id.clone(),
            })
    }
    pub fn retirement_callback(
        &self,
    ) -> impl Fn(SessionRef) -> BoxFuture<'static, ()> + Send + Sync + use<> {
        self.retire_binding(false)
    }
    /// Only use after the registration owner has committed the disposed marker.
    pub fn disposed_side_callback(
        &self,
    ) -> impl Fn(SessionRef) -> BoxFuture<'static, ()> + Send + Sync + use<> {
        self.retire_binding(true)
    }
    fn retire_binding(
        &self,
        delete: bool,
    ) -> impl Fn(SessionRef) -> BoxFuture<'static, ()> + Send + Sync + use<> {
        let weak = Arc::downgrade(&self.inner);
        move |target| {
            let inner = weak.upgrade();
            Box::pin(async move {
                if let Some(inner) = inner {
                    inner.prompts_before_load.end_for_close(&target);
                    inner.revoke_session_mcp_token(&target);
                    if let Some(binding) = inner.for_session(&target) {
                        binding
                            .connection
                            .notify_session_closed(&String::from(target.session_id.clone()));
                        binding.owners.retire_approval_binding(&target);
                        binding.owners.retire_centrally_settled(&target).await;
                        if delete {
                            let _deleted = binding
                                .connection
                                .delete_ephemeral_fork(String::from(target.session_id.clone()))
                                .await;
                        }
                    }
                    inner.on_session_closed(&target);
                }
            })
        }
    }
}
