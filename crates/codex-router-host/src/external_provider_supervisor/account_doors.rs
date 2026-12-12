//! Compose account-specific ACP connections with the same binding permit.
use super::{
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ExternalProviderBinding, ExternalProviderSupervisor,
    OperationId, ProviderOperationEffect, RuntimeBinding, SessionRef, SupervisorInner, failure,
};
use crate::provider_session_setup::BindingSessionSetup;
use codex_router_antigravity_pool::{DispatchLease, PoolError};
use std::sync::Arc;

pub(super) type AttachAccount = dyn Fn(&RuntimeBinding) + Send + Sync;

pub(super) fn compose_door(
    binding: ExternalProviderBinding,
    clock: &Arc<dyn router_clock::RuntimeClock>,
    store: &Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
    owner_hub: &Arc<switchboard_session_events::ProviderSessionEventHub>,
    mcp_tokens: &Option<Arc<collaboration_service::SessionMcpTokenRegistry>>,
) -> Arc<RuntimeBinding> {
    #[cfg(any(test, feature = "test-support"))]
    let owner_door_slot = binding.test_support.owner_door_slot.clone();
    let door_tokens = mcp_tokens.clone();
    let build_door = || {
        let owners = crate::session_owner_door::SessionOwnerDoor::new(
            #[cfg(any(test, feature = "test-support"))]
            binding.test_support.hold_writer_capacity,
            |tasks| binding.connection.session_provider(tasks),
            clock.clone(),
            store.clone(),
            owner_hub.clone(),
            binding.retirement.clone(),
            #[cfg(any(test, feature = "test-support"))]
            binding.test_support.preparation_fixture,
        )
        .with_mcp_tokens(door_tokens);
        #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
        let owners = owners.with_work_observer(binding.work_observer);
        let owners = Arc::new(owners);
        binding.ingress.attach(&owners);
        owners
    };
    #[cfg(not(any(test, feature = "test-support")))]
    let owners = build_door();
    #[cfg(any(test, feature = "test-support"))]
    let owners = {
        let owners = owner_door_slot.get().cloned().unwrap_or_else(build_door);
        let _existing = owner_door_slot.set(owners.clone());
        owners
    };

    Arc::new(RuntimeBinding {
        identity: binding.identity,
        profile: binding.profile,
        connection: binding.connection,
        retirement: binding.retirement,
        session_setup: BindingSessionSetup::default(),
        #[cfg(any(test, feature = "test-support"))]
        owner_door_slot,
        owners,
    })
}

impl SupervisorInner {
    pub(super) fn for_session(&self, target: &SessionRef) -> Option<Arc<RuntimeBinding>> {
        let binding = self.bindings.get(&target.endpoint)?;
        let Some(profile) = &binding.profile else {
            return Some(binding.clone());
        };
        let id = profile
            .pool
            .pin(&String::from(target.session_id.clone()))
            .ok()?;
        self.accounts.get(id)
    }
    pub(super) fn all_doors(&self) -> Vec<Arc<RuntimeBinding>> {
        let mut entries = self.accounts.all();
        entries.extend(
            self.bindings
                .values()
                .filter(|binding| binding.profile.is_none())
                .cloned(),
        );
        entries
    }
    pub(super) fn pin(&self, target: &SessionRef) -> Option<uuid::Uuid> {
        self.for_session(target)?
            .profile
            .as_ref()
            .map(|profile| profile.id)
    }
    pub(super) async fn account_door(
        &self,
        id: uuid::Uuid,
        revision: i64,
    ) -> Result<Arc<RuntimeBinding>, PoolError> {
        self.accounts
            .for_revision(id, revision, |old| async move {
                let mut profile = old.profile.clone().ok_or(PoolError::Unavailable)?;
                let pending = profile.pool.begin_runtime_replacement(id);
                old.retirement.cancel();
                old.owners.shutdown().await;
                old.connection.shutdown().await;
                let runtime = profile.start().await.inspect_err(|_| {
                    profile.pool.retire_runtime_if_current(id, pending);
                })?;
                profile.revision = revision;
                let mut binding = runtime.into_binding(old.identity.clone());
                binding.profile = Some(profile);
                let next = compose_door(
                    binding,
                    &self.clock,
                    &self.store,
                    &self.owner_hub,
                    &self.mcp_tokens,
                );
                next.session_setup
                    .set_work_roots(old.session_setup.work_roots());
                next.owners
                    .install_binding_permit(self.uncertainty.slot(&old.identity.endpoint));
                if let Some(attach) = self.attach_account.get() {
                    attach(&next);
                }
                Ok(next)
            })
            .await
    }
}

impl ExternalProviderSupervisor {
    #[cfg(feature = "runtime-test-support")]
    pub fn antigravity_pool_for_test(
        &self,
        endpoint: &collaboration_protocol::EndpointRef,
    ) -> Option<Arc<codex_router_antigravity_pool::AntigravityAccountPool>> {
        Some(
            self.inner
                .bindings
                .get(endpoint)?
                .profile
                .as_ref()?
                .pool
                .clone(),
        )
    }

    #[expect(clippy::result_large_err, reason = "Retain the typed dispatch refusal")]
    pub(super) async fn fence_prompt(
        &self,
        target: &SessionRef,
        operation: &OperationId,
    ) -> Result<Option<DispatchLease>, ConversationOperationFailure> {
        let lease = self.fence_dispatch(target, operation).await?;
        if let Some(entry) = self.inner.for_session(target)
            && let Some(profile) = &entry.profile
        {
            let action = profile.pool.prompt_fence_action(
                profile.id,
                &String::from(target.session_id.clone()),
                entry.owners.existing(target).is_some(),
            );
            match action {
                codex_router_antigravity_pool::PromptFenceAction::UseActive => {}
                codex_router_antigravity_pool::PromptFenceAction::RestorePinned => {
                    let unavailable =
                        || pool_failure(PoolError::Unavailable, operation, Some(target.clone()));
                    let owner = self.session_owner_for(target).map_err(|_| unavailable())?;
                    let attempt = codex_router_state::antigravity_accounts::new_identity(
                        self.inner.clock.utc_now(),
                    )
                    .map_err(|_| unavailable())?;
                    let outcome = owner.restore_for_delivery(attempt).await;
                    profile
                        .pool
                        .prompt_restore_decision(
                            outcome.as_ref().ok().map(|settled| &settled.reply),
                        )
                        .map_err(|error| pool_failure(error, operation, Some(target.clone())))?;
                }
            }
        }
        Ok(lease)
    }
    pub(super) fn session_door(
        &self,
        target: &SessionRef,
    ) -> Option<Arc<crate::session_owner_door::SessionOwnerDoor>> {
        Some(self.inner.for_session(target)?.owners.clone())
    }
    #[expect(
        clippy::result_large_err,
        reason = "Return the existing typed failure on the public admission path"
    )]
    pub(crate) async fn fence_dispatch(
        &self,
        target: &SessionRef,
        operation: &OperationId,
    ) -> Result<Option<DispatchLease>, ConversationOperationFailure> {
        let Some(binding) = self.inner.bindings.get(&target.endpoint) else {
            return Ok(None);
        };
        let Some(profile) = &binding.profile else {
            return Ok(None);
        };
        let refusal = |error| pool_failure(error, operation, Some(target.clone()));
        let session = String::from(target.session_id.clone());
        if profile.pool.pin(&session).is_err() {
            let record = self
                .inner
                .store
                .lock()
                .await
                .session_record(target)
                .await
                .map_err(|_| refusal(PoolError::Unavailable))?;
            let id = record
                .and_then(|row| row.antigravity_account_id)
                .ok_or_else(|| refusal(PoolError::Unavailable))?;
            profile
                .pool
                .record_pin(session.clone(), id)
                .map_err(refusal)?;
        }
        let id = profile.pool.pin(&session).map_err(refusal)?;
        let lease = profile.pool.dispatch_lease(id).await.map_err(refusal)?;
        let door = self
            .inner
            .account_door(id, lease.revision)
            .await
            .map_err(refusal)?;
        if door.retirement.is_cancelled() {
            let account = profile.pool.account(id).map_err(refusal)?;
            return Err(refusal(PoolError::RuntimeRetired(
                account.label.as_str().to_owned(),
            )));
        }
        if let Some(catalog) = self.owner_session_catalog(target).await
            && let Some(model) = catalog.effective_settings().model
        {
            profile.pool.set_session_family(
                session,
                codex_router_antigravity_pool::ModelFamily::for_model(Some(&model)),
            );
        }
        Ok(Some(lease))
    }
}
pub(super) fn pool_failure(
    error: PoolError,
    operation: &OperationId,
    target: Option<SessionRef>,
) -> ConversationOperationFailure {
    let kind = match error {
        PoolError::Busy => ConversationOperationFailureKind::Busy,
        PoolError::Authentication(_) | PoolError::Reauthenticating(_) => {
            ConversationOperationFailureKind::AuthenticationRequired
        }
        PoolError::NoEligible(_) | PoolError::RuntimeRetired(_) | PoolError::Unavailable => {
            ConversationOperationFailureKind::Unavailable
        }
    };
    failure(
        kind,
        ConversationOperationFailureStage::Validation,
        ProviderOperationEffect::None,
        &error.to_string(),
        operation.clone(),
        target,
    )
}
