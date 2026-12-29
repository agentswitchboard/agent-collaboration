use super::{
    ExternalProviderBinding, HostServices, HostSupervisor, PrepareProviderScratch,
    account_doors::ManagedDoors, managed_doors::ManagedEndpointBoot,
};
use collaboration_contracts::SessionTokenAtCreation;
use collaboration_protocol::ProviderBindingIdentity;
use collaboration_service::SessionMcpTokenRegistry;
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};
use switchboard_harness_controller::external_provider_supervisor::{
    account_doors::{EndpointDoorPoolPort, PoolBoot},
    supervisor_builder::{ExternalProviderSupervisorBuilder, ManagedEndpoint},
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
impl HostSupervisor {
    #[cfg(any(test, feature = "test-support"))]
    pub fn new(
        bindings: Vec<ExternalProviderBinding>,
        store: Arc<Mutex<ProviderOperationStore>>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, &'static str> {
        Self::new_with_hub(bindings, store, None, None, clock)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn new_with_hub(
        bindings: Vec<ExternalProviderBinding>,
        store: Arc<Mutex<ProviderOperationStore>>,
        hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
        prepare_scratch: Option<PrepareProviderScratch>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, &'static str> {
        let mcp_tokens = Arc::new(SessionMcpTokenRegistry::new());
        let supervisor =
            Self::new_with_mcp_tokens(bindings, store, hub, prepare_scratch, clock, mcp_tokens)?;
        supervisor.enable_unregistered_create_for_test();
        Ok(supervisor)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn new_with_mcp_tokens(
        bindings: Vec<ExternalProviderBinding>,
        store: Arc<Mutex<ProviderOperationStore>>,
        hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
        prepare_scratch: Option<PrepareProviderScratch>,
        clock: Arc<dyn router_clock::RuntimeClock>,
        mcp_tokens: Arc<SessionMcpTokenRegistry>,
    ) -> Result<Self, &'static str> {
        Self::new_with_managed_endpoints(
            bindings,
            Vec::new(),
            store,
            hub,
            prepare_scratch,
            clock,
            mcp_tokens,
        )
    }

    /// `managed` endpoints have no connection yet: their workers start on demand.
    pub(crate) fn new_with_managed_endpoints(
        bindings: Vec<ExternalProviderBinding>,
        managed: Vec<(ProviderBindingIdentity, ManagedEndpointBoot)>,
        store: Arc<Mutex<ProviderOperationStore>>,
        hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
        prepare_scratch: Option<PrepareProviderScratch>,
        clock: Arc<dyn router_clock::RuntimeClock>,
        mcp_tokens: Arc<SessionMcpTokenRegistry>,
    ) -> Result<Self, &'static str> {
        let session_token_at_creation: Arc<dyn SessionTokenAtCreation> = mcp_tokens.clone();
        Self::build(
            bindings,
            managed,
            store,
            hub,
            prepare_scratch,
            clock,
            session_token_at_creation,
            Some(Arc::new(
                crate::session_mcp_token_adapter::HostTokenCustody(mcp_tokens),
            )),
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_session_tokens(
        bindings: Vec<ExternalProviderBinding>,
        store: Arc<Mutex<ProviderOperationStore>>,
        hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
        prepare_scratch: Option<PrepareProviderScratch>,
        clock: Arc<dyn router_clock::RuntimeClock>,
        session_token_at_creation: Arc<dyn SessionTokenAtCreation>,
    ) -> Result<Self, &'static str> {
        let supervisor = Self::build(
            bindings,
            Vec::new(),
            store,
            hub,
            prepare_scratch,
            clock,
            session_token_at_creation,
            None,
        )?;
        supervisor.enable_unregistered_create_for_test();
        Ok(supervisor)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The supervisor takes the Host's stores, clock and token custody."
    )]
    fn build(
        bindings: Vec<ExternalProviderBinding>,
        managed: Vec<(ProviderBindingIdentity, ManagedEndpointBoot)>,
        store: Arc<Mutex<ProviderOperationStore>>,
        hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
        prepare_scratch: Option<PrepareProviderScratch>,
        clock: Arc<dyn router_clock::RuntimeClock>,
        session_token_at_creation: Arc<dyn SessionTokenAtCreation>,
        mcp_tokens: Option<crate::session_mcp_token_port::TokenCustody>,
    ) -> Result<Self, &'static str> {
        #[cfg(test)]
        let fixture_store = store.clone();
        let shared = Arc::new(switchboard_session_store::SharedSessionStore::new(store));
        let store: Arc<dyn switchboard_session_store_contracts::SessionStore> = shared.clone();
        let owner_hub = hub.unwrap_or_else(|| {
            Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
                clock.clone(),
                Arc::new(collaboration_service::StoreRegistrationScopeLookup::new(
                    shared,
                )),
            ))
        });

        let mut pools: HashMap<_, Arc<OnceLock<Arc<ManagedDoors>>>> = HashMap::new();
        let approvals = super::harness_connection::ApprovalInstaller::default();
        let mut connections = Vec::new();
        for binding in bindings {
            let boot = if binding.profile.is_some() {
                let slot: Arc<OnceLock<Arc<ManagedDoors>>> = pools
                    .entry(binding.identity.endpoint.clone())
                    .or_insert_with(Arc::default)
                    .clone();
                let profile = binding.profile.clone();
                let install = approvals.clone();
                let store = store.clone();
                Some(Box::new(move |door| {
                    let profile = profile
                        .as_ref()
                        .ok_or("external provider endpoint binding must be unique")?;
                    if let Some(existing) = slot.get() {
                        existing.install_boot(door, profile)?;
                        return Ok(existing.clone() as Arc<dyn EndpointDoorPoolPort>);
                    }
                    let managed =
                        Arc::new(ManagedDoors::older_pool(door, profile, install, store)?);
                    slot.set(managed.clone())
                        .map_err(|_| "endpoint pool already installed")?;
                    Ok(managed as Arc<dyn EndpointDoorPoolPort>)
                }) as PoolBoot)
            } else {
                None
            };
            connections.push(binding.into_controller(approvals.clone(), boot));
        }
        let mut managed_endpoints = Vec::new();
        for (identity, boot) in managed {
            let doors = Arc::new(ManagedDoors::managed(
                boot,
                approvals.clone(),
                store.clone(),
            ));
            let slot: &Arc<OnceLock<_>> = pools.entry(identity.endpoint.clone()).or_default();
            slot.set(doors.clone())
                .map_err(|_| "endpoint pool already installed")?;
            managed_endpoints.push(ManagedEndpoint {
                identity,
                pool: doors as Arc<dyn EndpointDoorPoolPort>,
            });
        }
        let inner = Arc::new(HostServices {
            central_start_admission: Arc::default(),
            release_codex: Default::default(),
            title_producer: OnceLock::new(),
            central_registration_stop: tokio_util::sync::CancellationToken::new(),
            operation_tasks: tokio_util::task::TaskTracker::new(),
            clock: clock.clone(),
            owner_hub: owner_hub.clone(),
            store: store.clone(),
            approvals,
            #[cfg(test)]
            fixture_store,
            #[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
            pools,
        });
        let (controller, intake) = ExternalProviderSupervisorBuilder {
            bindings: connections,
            managed: managed_endpoints,
            store,
            owner_hub: owner_hub.clone(),
            clock,
            prepare_scratch,
            mcp_tokens,
            session_token_at_creation,
            authority: inner.clone(),
            titles: inner.clone(),
            operation_tasks: inner.operation_tasks.clone(),
            central_registration_stop: inner.central_registration_stop.clone(),
        }
        .build()?;
        let supervisor = Self {
            controller,
            intake,
            services: inner,
            #[cfg(any(test, feature = "test-support"))]
            allow_unregistered_create_for_test: Default::default(),
        };
        supervisor.forward_session_titles_from(&owner_hub);
        Ok(supervisor)
    }
}
