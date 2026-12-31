//! Build a native connection per enrolled profile under one public identity.
use super::{
    Arc, EndpointRef, ExternalProviderLaunchBinding, ExternalProviderRuntime, Mutex, ProviderKind,
    ProviderOperationStore, ProviderSessionEventHub, built_in_provider_profile,
};
use acp_provider_adapters::antigravity_profile_adapter::{
    NativeAntigravityCli, ProbeUnavailable, ensure_profile_acp_settings,
    prune_session_process_logs, prune_stale_router_mcp_cache_dirs,
};
use codex_router_antigravity_pool::{AntigravityAccountPool, PoolError};
use router_clock::RuntimeClock;
use uuid::Uuid;

use crate::external_provider_supervisor::{AccountDoorStarter, ProfileLaunch, StartedAccountDoor};
use codex_router_antigravity_pool::DoorEpoch;
use std::{future::Future, path::PathBuf, pin::Pin};

struct NativeAccountStarter {
    pool: Arc<AntigravityAccountPool>,
    cli: Arc<NativeAntigravityCli>,
    root: PathBuf,
    #[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
    fixture_arguments: Option<Vec<String>>,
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
}
impl NativeAccountStarter {
    async fn launch_profile(&self, id: Uuid) -> Result<ExternalProviderRuntime, PoolError> {
        let account = self.pool.account(id)?;
        let profile_home = account.profile_home.path().to_owned();
        let router_root = self.root.clone();
        let settings = tokio::task::spawn_blocking(move || -> Result<(), ProbeUnavailable> {
            ensure_profile_acp_settings(&profile_home)?;
            match prune_stale_router_mcp_cache_dirs(&router_root, &profile_home) {
                Ok(pruned) => tracing::debug!(pruned, "pruned stale Antigravity MCP caches"),
                Err(error) => {
                    tracing::warn!(error = %error.kind(), "could not prune Antigravity MCP caches");
                }
            }
            if let Err(error) = prune_session_process_logs(&router_root, &profile_home) {
                tracing::warn!(error = %error.kind(), "could not prune Antigravity session logs");
            }
            Ok(())
        })
        .await;

        settings
            .map_err(|_| PoolError::Unavailable)?
            .map_err(|_| PoolError::Unavailable)?;
        let launch = self
            .cli
            .launch(account.profile_home.path())
            .map_err(|_| PoolError::Unavailable)?;
        #[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
        let launch = match &self.fixture_arguments {
            Some(arguments) => crate::ExternalProviderLaunch {
                arguments: arguments.clone(),
                ..launch
            },
            None => launch,
        };
        let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
            launch,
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
        if !runtime.attach_turn_quota(self.pool.inspector(id)?) {
            let _closed =
                crate::external_provider_supervisor::HarnessConnection::shutdown(&runtime).await;
            return Err(PoolError::Unavailable);
        }
        Ok(runtime)
    }
}

impl AccountDoorStarter for NativeAccountStarter {
    fn start_account_door(
        &self,
        id: Uuid,
        _epoch: DoorEpoch,
    ) -> Pin<Box<dyn Future<Output = Result<StartedAccountDoor, PoolError>> + Send + '_>> {
        Box::pin(async move {
            let runtime = self.launch_profile(id).await?;
            Ok(Box::new(move |identity| runtime.into_binding(identity)) as StartedAccountDoor)
        })
    }
}

enum BootProfile {
    Started(Box<ExternalProviderRuntime>, ProfileLaunch),
    RetiredAtBoot { boot_revision: i64 },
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
    #[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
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
    let starter = Arc::new(NativeAccountStarter {
        pool: pool.clone(),
        cli,
        root,
        servers,
        hub,
        endpoint: hub_endpoint,
        clock,
        #[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
        fixture_arguments: (binding.fixture_principal.is_some()
            && binding.launch.arguments != ["acp"])
        .then(|| binding.launch.arguments.clone()),
    });
    let mut started = Vec::new();
    for account in pool.accounts() {
        let id = account.account_id.uuid();
        let mut boot_revision = account.fence.revision;
        let result = async {
            let lease = pool.dispatch_lease(id).await?;
            boot_revision = lease.revision;
            let runtime = starter.launch_profile(id).await?;
            Ok::<_, PoolError>(BootProfile::Started(
                Box::new(runtime),
                ProfileLaunch {
                    pool: pool.clone(),
                    id,
                    revision: lease.revision,
                    starter: starter.clone(),
                },
            ))
        }
        .await;
        match result.unwrap_or_else(|error| {
            tracing::warn!(%error,"native profile not ready");
            BootProfile::RetiredAtBoot { boot_revision }
        }) {
            BootProfile::Started(runtime, profile) => started.push((*runtime, profile)),
            BootProfile::RetiredAtBoot { boot_revision } => {
                pool.retire_at_boot(id, boot_revision)?
            }
        }
    }
    Ok(started)
}

#[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
struct EnrolledFixture(String);
#[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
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

#[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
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
