//! Build a native connection per enrolled profile under one public identity.
use super::{
    Arc, EndpointRef, ExternalProviderLaunchBinding, ExternalProviderRuntime, Mutex, ProviderKind,
    ProviderOperationStore, ProviderSessionEventHub, built_in_provider_profile,
};
use acp_provider_adapters::antigravity_profile_adapter::{
    NativeAntigravityCli, ProbeUnavailable, ensure_profile_acp_settings,
    prune_stale_router_mcp_cache_dirs,
};
use codex_router_antigravity_pool::{AntigravityAccountPool, PoolError};
use router_clock::RuntimeClock;
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct ProfileLaunch {
    pub(crate) pool: Arc<AntigravityAccountPool>,
    pub(crate) id: Uuid,
    pub(crate) revision: i64,
    launch: crate::ExternalProviderLaunch,
    servers: Vec<acp_client_runtime::McpHttpServer>,
    hub: Arc<ProviderSessionEventHub>,
    endpoint: message_board::SessionEndpointRef,
    clock: Arc<dyn RuntimeClock>,
}
impl ProfileLaunch {
    pub(crate) fn endpoint_retirement(&self) -> super::CancellationToken {
        let token = super::CancellationToken::new();
        let signal = token.clone();
        let pool = self.pool.clone();
        tokio::spawn(async move {
            pool.wait_endpoint_retired().await;
            signal.cancel();
        });
        token
    }

    pub(crate) async fn start(&self) -> Result<ExternalProviderRuntime, PoolError> {
        let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
            self.launch.clone(),
            built_in_provider_profile(ProviderKind::Antigravity).model_picker,
            self.servers.clone(),
            self.hub.clone(),
            self.endpoint.clone(),
            Arc::new(acp_provider_adapters::AntigravityAcpBehavior),
            self.clock.clone(),
        )
        .await
        .map_err(|_| PoolError::Unavailable)?;
        runtime
            .set_endpoint_id(ProviderKind::Antigravity.canonical_endpoint_id().into())
            .await;
        if !runtime.attach_turn_quota(self.pool.inspector(self.id)?) {
            let _closed =
                crate::external_provider_supervisor::HarnessConnection::shutdown(&runtime).await;
            return Err(PoolError::Unavailable);
        }
        let id = self.id;
        let pool = self.pool.clone();
        let generation = pool.register_live_runtime(id);
        let retirement = runtime.retirement();
        tokio::spawn(async move {
            retirement.cancelled().await;
            pool.retire_runtime_if_current(id, generation);
        });
        Ok(runtime)
    }
}

pub(crate) async fn start_profiles(
    binding: &ExternalProviderLaunchBinding,
    store: &Mutex<ProviderOperationStore>,
    endpoint: &EndpointRef,
    servers: Vec<acp_client_runtime::McpHttpServer>,
    hub: Arc<ProviderSessionEventHub>,
    hub_endpoint: message_board::SessionEndpointRef,
    clock: Arc<dyn RuntimeClock>,
) -> Result<Vec<(ExternalProviderRuntime, ProfileLaunch)>, PoolError> {
    let root = binding
        .antigravity_root
        .clone()
        .ok_or(PoolError::Unavailable)?;
    let cli = Arc::new(NativeAntigravityCli {
        executable: binding.launch.executable.clone(),
    });
    let probes: Arc<dyn acp_provider_adapters::antigravity_profile_adapter::AntigravityCliPort> =
        cli.clone();
    #[cfg(any(test, feature = "test-support"))]
    let probes: Arc<
        dyn acp_provider_adapters::antigravity_profile_adapter::AntigravityCliPort,
    > = if let Some(principal) = &binding.fixture_principal {
        Arc::new(EnrolledFixture(principal.clone()))
    } else {
        probes
    };
    let pool = AntigravityAccountPool::open(root.clone(), clock.clone(), probes).await?;
    let sessions = store
        .lock()
        .await
        .list_sessions(endpoint)
        .await
        .map_err(|_| PoolError::Unavailable)?;
    for session in sessions {
        let Some(account_id) = session.antigravity_account_id else {
            tracing::warn!(
                session_id = %String::from(session.target.session_id),
                "skipping legacy Antigravity session without persisted account pin"
            );
            continue;
        };
        pool.record_pin(String::from(session.target.session_id), account_id)?;
    }
    let mut started = Vec::new();
    for account in pool.accounts() {
        let id = account.account_id.uuid();
        let pending = pool.begin_runtime_replacement(id);
        let lease = match pool.dispatch_lease(id).await {
            Ok(lease) => lease,
            Err(error) => {
                pool.retire_runtime_if_current(id, pending);
                tracing::warn!(%error,"native profile not ready");
                continue;
            }
        };
        let profile_home = account.profile_home.path().to_owned();
        let router_root = root.clone();
        let settings = tokio::task::spawn_blocking(move || -> Result<(), ProbeUnavailable> {
            ensure_profile_acp_settings(&profile_home)?;
            match prune_stale_router_mcp_cache_dirs(&router_root, &profile_home) {
                Ok(pruned) => tracing::debug!(pruned, "pruned stale Antigravity MCP caches"),
                Err(error) => {
                    tracing::warn!(error = %error.kind(), "could not prune Antigravity MCP caches");
                }
            }
            Ok(())
        })
        .await;
        let Ok(Ok(())) = settings else {
            pool.retire_runtime_if_current(id, pending);
            tracing::warn!("skipping Antigravity profile with unavailable ACP settings");
            continue;
        };
        let Ok(launch) = cli.launch(account.profile_home.path()) else {
            pool.retire_runtime_if_current(id, pending);
            tracing::warn!("skipping Antigravity profile with invalid ACP launch configuration");
            continue;
        };
        #[cfg(any(test, feature = "test-support"))]
        // Scripted agents supply their own argv. The native AGY fixture needs
        // the adapter's profile flags even when its principal is pre-enrolled.
        let launch = if binding.fixture_principal.is_some() && binding.launch.arguments != ["acp"] {
            crate::ExternalProviderLaunch {
                arguments: binding.launch.arguments.clone(),
                ..launch
            }
        } else {
            launch
        };
        let profile = ProfileLaunch {
            pool: pool.clone(),
            id,
            revision: lease.revision,
            launch,
            servers: servers.clone(),
            hub: hub.clone(),
            endpoint: hub_endpoint.clone(),
            clock: clock.clone(),
        };
        if let Ok(runtime) = profile.start().await {
            started.push((runtime, profile));
        } else {
            pool.retire_runtime_if_current(id, pending);
        }
    }
    Ok(started)
}

#[cfg(any(test, feature = "test-support"))]
struct EnrolledFixture(String);
#[cfg(any(test, feature = "test-support"))]
impl acp_provider_adapters::antigravity_profile_adapter::AntigravityCliPort for EnrolledFixture {
    fn status<'a>(
        &'a self,
        _: &'a std::path::Path,
    ) -> acp_provider_adapters::antigravity_profile_adapter::Probe<'a, Option<String>> {
        Box::pin(async move { Ok(Some(self.0.clone())) })
    }
    fn usage<'a>(
        &'a self,
        _: &'a std::path::Path,
    ) -> acp_provider_adapters::antigravity_profile_adapter::Probe<
        'a,
        acp_provider_adapters::antigravity_profile_adapter::Usage,
    > {
        Box::pin(async {
            Ok(acp_provider_adapters::antigravity_profile_adapter::Usage {
                gemini: None,
                third_party: None,
            })
        })
    }
}

#[cfg(any(test, feature = "test-support"))]
impl ExternalProviderLaunchBinding {
    pub async fn register_fixture_profile(
        &mut self,
        root: &std::path::Path,
        id: uuid::Uuid,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use codex_router_state::antigravity_accounts::{
            AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome,
            EnrolledPrincipal,
        };
        let store = codex_router_state::sqlite::AsyncSqliteStateStore::open(
            &codex_router_state::provider_proxy_database_path(root),
        )
        .await?;
        let profile = root.join("fixture-profile");
        codex_router_antigravity_pool::profile_lock::private_directory(&profile)?;
        let identity = "fixture";
        let instant = chrono::DateTime::from_timestamp(100, 0).ok_or("invalid fixture time")?;
        store
            .register_antigravity_account(
                AntigravityAccountId::try_from(id)?,
                &AntigravityAccountLabel::parse("fixture")?,
                &AntigravityProfileHome::parse(&profile)?,
                &EnrolledPrincipal::from_status(identity)?,
                instant,
            )
            .await?;
        store.close().await?;
        self.antigravity_root = Some(root.to_path_buf());
        self.fixture_principal = Some(identity.into());
        Ok(())
    }
}
