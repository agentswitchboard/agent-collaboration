//! Test-only supervisor construction with fixture custody and admissions.
#[cfg(test)]
use super::SessionTokenAtCreation;
use super::{
    Arc, ExternalProviderBinding, HostSupervisor, Mutex, PrepareProviderScratch,
    ProviderOperationStore, SessionMcpTokenRegistry,
};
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

    #[cfg(test)]
    pub(in super::super) fn new_with_test_custody(
        binding: ExternalProviderBinding,
        store: Arc<Mutex<ProviderOperationStore>>,
        hub: Arc<switchboard_session_events::ProviderSessionEventHub>,
        clock: Arc<dyn router_clock::RuntimeClock>,
        tokens: Arc<SessionMcpTokenRegistry>,
        custody: crate::session_mcp_token_port::TokenCustody,
    ) -> Result<Self, &'static str> {
        Self::build(
            vec![binding],
            store,
            Some(hub),
            None,
            clock,
            tokens,
            Some(custody),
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
}
