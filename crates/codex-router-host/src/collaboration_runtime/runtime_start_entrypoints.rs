//! Public startup choices delegate to one runtime composition.
use super::super::{HostCollaborationInputs, RouterExecutableRelation};
use super::{
    CancellationToken, CollaborationRuntime, CollaborationRuntimeInputs, SchemaDigest, io,
};

#[cfg(test)]
type BeforeProviderRetention = Box<dyn FnOnce(&CollaborationRuntime) + Send>;

pub(super) fn native_digest(
    inputs: &CollaborationRuntimeInputs,
) -> io::Result<Option<SchemaDigest>> {
    Ok(if let Some(export) = &inputs.native_schema {
        super::super::schema_bundle_retention::publish_in_use_schema_bundle(
            &inputs.directory,
            export.bundle(),
        )?;
        let encoded = format!(
            "sha256:{}",
            export
                .bundle()
                .digest()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        Some(SchemaDigest::try_from(encoded).map_err(io::Error::other)?)
    } else {
        None
    })
}

impl CollaborationRuntime {
    /// Binds both private listeners before spawning tasks. No native process is started.
    pub async fn start(inputs: CollaborationRuntimeInputs) -> io::Result<Self> {
        Self::start_with_external_providers(inputs, Vec::new()).await
    }

    pub async fn start_with_external_providers(
        inputs: CollaborationRuntimeInputs,
        provider_launches: Vec<crate::ExternalProviderStartup>,
    ) -> io::Result<Self> {
        Box::pin(Self::start_with_optional_router_proxy_endpoint(
            None,
            inputs,
            provider_launches,
            std::sync::Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            None,
            None,
            std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
            None,
            None,
            true,
            &CancellationToken::new(),
        ))
        .await
    }

    #[cfg(feature = "runtime-test-support")]
    pub async fn start_isolated_fixture_without_central_auth(
        inputs: CollaborationRuntimeInputs,
        provider_launches: Vec<crate::ExternalProviderStartup>,
    ) -> io::Result<Self> {
        Box::pin(Self::start_with_optional_router_proxy_endpoint(
            None,
            inputs,
            provider_launches,
            std::sync::Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            None,
            None,
            std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
            None,
            None,
            false,
            &CancellationToken::new(),
        ))
        .await
    }

    pub(crate) async fn start_for_host_with_router_proxy_endpoint(
        host_inputs: HostCollaborationInputs,
        provider_launches: Vec<crate::ExternalProviderStartup>,
        router_executable_check: std::sync::Arc<dyn collaboration_mcp::RouterExecutableCheck>,
        worker_clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
        stop_now: &CancellationToken,
        #[cfg(test)] before_retention: Option<BeforeProviderRetention>,
    ) -> io::Result<Self> {
        let composition_started_at = worker_clock.monotonic_now();
        crate::debug_readiness_timing::record_with_clock(
            "collaborationRuntimeBegin",
            composition_started_at,
            worker_clock.as_ref(),
        );
        let prepared_exposure = crate::tailscale_exposure::PreparedTailscaleExposure::prepare(
            host_inputs.remote_access,
        )
        .await?;
        let mut runtime = Box::pin(Self::start_with_optional_router_proxy_endpoint(
            if host_inputs.harness_accounts_v2 {
                Some(
                    host_inputs
                        .message_roots
                        .as_ref()
                        .map(|roots| roots.router_root())
                        .or_else(|| host_inputs.collaboration_runtime.directory.parent())
                        .ok_or_else(|| io::Error::other("missing account root"))?
                        .to_owned(),
                )
            } else {
                None
            },
            host_inputs.collaboration_runtime,
            provider_launches,
            router_executable_check,
            Some(host_inputs.router_proxy_endpoint),
            prepared_exposure,
            worker_clock.clone(),
            host_inputs.message_roots,
            host_inputs.antigravity_conversations_directory,
            true,
            stop_now,
        ))
        .await?;
        crate::debug_readiness_timing::record_with_clock(
            "collaborationRuntimeReady",
            composition_started_at,
            worker_clock.as_ref(),
        );
        #[cfg(test)]
        if let Some(before_retention) = before_retention {
            before_retention(&runtime);
        }
        let retention_started_at = worker_clock.monotonic_now();
        if let Err(error) = runtime
            .configure_provider_operation_retention(host_inputs.provider_operation_retention_days)
            .await
        {
            let cleanup = runtime.shutdown_with_stop_now(stop_now).await;
            return Err(match cleanup {
                Ok(()) => error,
                Err(cleanup) => io::Error::other(format!("{error}; startup cleanup: {cleanup}")),
            });
        }
        crate::debug_readiness_timing::record_with_clock(
            "providerRetentionConfigured",
            retention_started_at,
            worker_clock.as_ref(),
        );
        Ok(runtime)
    }

    #[cfg(feature = "runtime-test-support")]
    pub async fn start_with_harness_accounts(
        inputs: CollaborationRuntimeInputs,
        clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
        account_root: Option<std::path::PathBuf>,
    ) -> io::Result<Self> {
        Box::pin(Self::start_with_optional_router_proxy_endpoint(
            account_root,
            inputs,
            Vec::new(),
            std::sync::Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            None,
            None,
            clock,
            None,
            None,
            false,
            &CancellationToken::new(),
        ))
        .await
    }

    /// Opt-in accounts (with `account_root`) together with real provider launches.
    #[cfg(feature = "runtime-test-support")]
    pub async fn start_with_account_providers(
        inputs: CollaborationRuntimeInputs,
        clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
        account_root: Option<std::path::PathBuf>,
        providers: Vec<crate::ExternalProviderStartup>,
    ) -> io::Result<Self> {
        Box::pin(Self::start_with_optional_router_proxy_endpoint(
            account_root,
            inputs,
            providers,
            std::sync::Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            None,
            None,
            clock,
            None,
            None,
            false,
            &CancellationToken::new(),
        ))
        .await
    }

    #[cfg(feature = "runtime-test-support")]
    pub async fn wait_for_provider_retirement_for_test(&mut self) -> io::Result<()> {
        self.provider_retirement_tasks
            .join_next()
            .await
            .ok_or_else(|| io::Error::other("no provider retirement registered"))?
            .map_err(io::Error::other)?
    }

    #[cfg(feature = "runtime-test-support")]
    pub async fn start_with_test_clock(
        inputs: CollaborationRuntimeInputs,
        worker_clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
    ) -> io::Result<Self> {
        Self::runtime_test_start_with_provider_clock(inputs, Vec::new(), worker_clock).await
    }

    #[cfg(feature = "runtime-test-support")]
    pub async fn runtime_test_start_with_provider_clock(
        inputs: CollaborationRuntimeInputs,
        providers: Vec<crate::ExternalProviderStartup>,
        worker_clock: std::sync::Arc<dyn router_clock::RuntimeClock>,
    ) -> io::Result<Self> {
        Box::pin(Self::start_with_optional_router_proxy_endpoint(
            None,
            inputs,
            providers,
            std::sync::Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            None,
            None,
            worker_clock,
            None,
            None,
            false,
            &CancellationToken::new(),
        ))
        .await
    }
}
