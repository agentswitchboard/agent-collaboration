//! A runtime-test start with the message system and session read serving composed, on an
//! injected clock (`mac-cutover/DEL-15`, Lead decision G13): the same composition the Host
//! lifecycle runs, without the lifecycle's system clock.

use std::io;
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::sync::Arc;

use super::session_read_composition::SessionReadHostFacts;
use super::{CollaborationRuntime, CollaborationRuntimeInputs, HostMessageStartup};
use crate::tailscale_exposure::PreparedTailscaleExposure;
use crate::tailscale_process::TailscaleCommand;

/// The Tailscale HTTPS port a test's remote access serves on through the stand-in.
pub const TEST_TAILSCALE_HTTPS_PORT: u16 = 8443;

/// How a runtime-test start serves remote access through Tailscale Serve.
#[derive(Clone, Debug)]
pub enum TestTailscaleExposure {
    /// A Tailscale CLI stand-in, served on [`TEST_TAILSCALE_HTTPS_PORT`] exactly as with the
    /// real CLI.
    StandIn(crate::ChildCommandSpec),
    /// This machine's real `tailscale` CLI, served on an isolated HTTPS port the caller
    /// allocated.
    Real { https_port: NonZeroU16 },
}

/// What a runtime-test start composes beyond [`CollaborationRuntimeInputs`].
pub struct MessageSystemTestStart {
    /// The Router root the message system and its enrollment live under.
    pub router_root: PathBuf,
    /// Starts the message system, as the Host's own start does.
    pub message_system: crate::HostMessageSystemFixture,
    /// Checks the local owner proofs the session read tools admit.
    pub local_owner_proofs: switchboard_ticket_authority::LocalOwnerProofVerifier,
    /// When given, the runtime serves remote access through Tailscale Serve.
    pub tailscale: Option<TestTailscaleExposure>,
    /// The key custody session secrets are sealed under, instead of the login Keychain.
    pub session_key_custody:
        Option<codex_router_secret_store::data_key_custody::KeychainDataKeyCustody>,
}

impl CollaborationRuntime {
    /// Starts the runtime with the message system `start` describes and the session read tools
    /// served for its Router root's enrollment; every time read comes from `worker_clock`.
    ///
    /// # Errors
    ///
    /// Startup composition failed, Tailscale preflight refused, or the read run id could not
    /// be minted.
    pub async fn runtime_test_start_with_message_system(
        inputs: CollaborationRuntimeInputs,
        providers: Vec<crate::ExternalProviderStartup>,
        start: MessageSystemTestStart,
        worker_clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> io::Result<Self> {
        Self::start_message_fixture(inputs, providers, start, worker_clock, false, false).await
    }

    /// Serves the same authenticated callers and raw ACP refusal as a production Host.
    pub async fn runtime_test_start_with_authenticated_message_system(
        inputs: CollaborationRuntimeInputs,
        providers: Vec<crate::ExternalProviderStartup>,
        start: MessageSystemTestStart,
        worker_clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> io::Result<Self> {
        Self::start_message_fixture(inputs, providers, start, worker_clock, true, false).await
    }

    pub async fn start_authenticated_account_providers_fixture(
        inputs: CollaborationRuntimeInputs,
        providers: Vec<crate::ExternalProviderStartup>,
        start: MessageSystemTestStart,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> io::Result<Self> {
        Self::start_message_fixture(inputs, providers, start, clock, true, true).await
    }

    /// The bearer a program of `session` would hold; an earlier one stops working.
    pub fn session_bearer_for_test(
        &self,
        session: &collaboration_protocol::SessionRef,
    ) -> io::Result<String> {
        let bound = self.mcp_tokens.mint_bound(session.clone(), None)?;
        Ok(bound.bearer_token().to_owned())
    }

    /// A bearer whose session has no id yet.
    pub fn unbound_bearer_for_test(
        &self,
        endpoint: collaboration_protocol::EndpointRef,
    ) -> io::Result<String> {
        let operation = String::from(super::new_service_uuid()?)
            .try_into()
            .map_err(io::Error::other)?;
        let pending = self.mcp_tokens.mint_pending(endpoint, operation, None)?;
        Ok(pending.bearer_token().to_owned())
    }

    pub async fn start_authenticated_account_fixture(
        inputs: CollaborationRuntimeInputs,
        start: MessageSystemTestStart,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> io::Result<Self> {
        Self::start_message_fixture(inputs, Vec::new(), start, clock, true, true).await
    }

    async fn start_message_fixture(
        inputs: CollaborationRuntimeInputs,
        providers: Vec<crate::ExternalProviderStartup>,
        start: MessageSystemTestStart,
        worker_clock: Arc<dyn router_clock::RuntimeClock>,
        enforce_mcp_session_auth: bool,
        harness_accounts_v2: bool,
    ) -> io::Result<Self> {
        let MessageSystemTestStart {
            router_root,
            message_system,
            local_owner_proofs,
            tailscale,
            session_key_custody,
        } = start;
        let facts = SessionReadHostFacts::mint(local_owner_proofs, worker_clock.as_ref())
            .map_err(io::Error::other)?;
        let mut startup = HostMessageStartup::new(router_root.clone(), router_root.join("secrets"))
            .with_fixture(Some(message_system))
            .with_session_read_facts(facts);
        if let Some(custody) = session_key_custody {
            startup = startup.with_session_key_custody_fixture(custody);
        }
        let exposure = match tailscale {
            Some(TestTailscaleExposure::StandIn(command)) => {
                let port = NonZeroU16::new(TEST_TAILSCALE_HTTPS_PORT)
                    .ok_or_else(|| io::Error::other("test Tailscale port"))?;
                PreparedTailscaleExposure::prepare_with_command(
                    Some(crate::RemoteAccess::tailscale(port)),
                    TailscaleCommand::fixture(command),
                )
                .await?
            }
            Some(TestTailscaleExposure::Real { https_port }) => {
                PreparedTailscaleExposure::prepare_with_command(
                    Some(crate::RemoteAccess::tailscale(https_port)),
                    TailscaleCommand::default(),
                )
                .await?
            }
            None => None,
        };
        Box::pin(Self::start_with_optional_router_proxy_endpoint(
            harness_accounts_v2.then_some(router_root),
            inputs,
            providers,
            Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                collaboration_protocol::RouterExecutableRelation::Match,
            )),
            None,
            exposure,
            worker_clock,
            Some(startup),
            None,
            enforce_mcp_session_auth,
            super::startup_composition::runtime_start_entrypoints::runtime_test_own_program_policy(
            ),
            &tokio_util::sync::CancellationToken::new(),
        ))
        .await
    }

    /// The enrolled runtime's real registrar for seeding an ordinary operator-created parent.
    #[cfg(feature = "test-support")]
    pub fn registration_for_test(
        &self,
    ) -> Option<&switchboard_session_registration::ProviderSessionRegistration> {
        self.registration.as_ref()?.get()
    }

    /// The runtime's managed provider supervisor, for tests that start sessions through it.
    #[must_use]
    pub fn provider_supervisor_for_test(&self) -> Option<Arc<crate::ExternalProviderSupervisor>> {
        self.external_provider_supervisor.clone()
    }
}
