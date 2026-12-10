//! A runtime-test start with the message system and session read serving composed, on an
//! injected clock (`mac-cutover/DEL-15`, Lead decision G13): the same composition the Host
//! lifecycle runs, without the lifecycle's system clock.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use super::session_read_composition::SessionReadHostFacts;
use super::{CollaborationRuntime, CollaborationRuntimeInputs, HostMessageStartup};

impl CollaborationRuntime {
    /// Starts the runtime with the message system `message_system` starts under `router_root`,
    /// and the session read tools served for that root's enrollment, checked by
    /// `local_owner_proofs`; every time read comes from `worker_clock`.
    ///
    /// # Errors
    ///
    /// Startup composition failed, or the read run id could not be minted.
    pub async fn runtime_test_start_with_message_system(
        inputs: CollaborationRuntimeInputs,
        providers: Vec<crate::ExternalProviderStartup>,
        router_root: PathBuf,
        message_system: crate::HostMessageSystemFixture,
        local_owner_proofs: switchboard_ticket_authority::LocalOwnerProofVerifier,
        worker_clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> io::Result<Self> {
        let facts = SessionReadHostFacts::mint(local_owner_proofs, worker_clock.as_ref())
            .map_err(io::Error::other)?;
        let startup = HostMessageStartup::new(router_root.clone(), router_root.join("secrets"))
            .with_fixture(Some(message_system))
            .with_session_read_facts(facts);
        Box::pin(Self::start_with_optional_router_proxy_endpoint(
            inputs,
            providers,
            Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                collaboration_protocol::RouterExecutableRelation::Match,
            )),
            None,
            None,
            worker_clock,
            Some(startup),
            None,
            false,
        ))
        .await
    }
}
