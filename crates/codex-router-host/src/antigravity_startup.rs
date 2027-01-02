//! Build a native connection per enrolled profile under one public identity.
use super::{
    Arc, EndpointRef, ExternalProviderLaunchBinding, ExternalProviderRuntime, Mutex, ProviderKind,
    ProviderOperationStore, ProviderSessionEventHub, built_in_provider_profile,
};
use acp_provider_adapters::antigravity_profile_adapter::{
    AntigravityCliPort, NativeAntigravityCli, prepare_profile_for_launch,
};
use acp_provider_adapters::antigravity_topology_a::any_profile_has_unmigrated_data;
use codex_router_antigravity_pool::{AntigravityAccountPool, DoorEpoch, PoolError};
use router_clock::RuntimeClock;
use uuid::Uuid;

use crate::external_provider_supervisor::{AccountDoorStarter, ProfileLaunch, StartedAccountDoor};
use std::{future::Future, path::PathBuf, pin::Pin};

struct NativeAccountStarter {
    pool: Arc<AntigravityAccountPool>,
    cli: Arc<NativeAntigravityCli>,
    root: PathBuf,
    shared_app_data_dir: Option<PathBuf>,
    allow_linking: bool,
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
        let home = account.profile_home.path().to_owned();
        let root = self.root.clone();
        let shared = self.shared_app_data_dir.clone();
        let allow_linking = self.allow_linking;
        tokio::task::spawn_blocking(move || {
            prepare_profile_for_launch(&root, &home, shared.as_deref(), allow_linking)
        })
        .await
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
        self.pool
            .record_front(id, runtime.client.live_process(), runtime.retirement());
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

pub(crate) async fn start_profiles(
    binding: &ExternalProviderLaunchBinding,
    store: &Mutex<ProviderOperationStore>,
    endpoint: &EndpointRef,
    servers: Vec<acp_client_runtime::McpHttpServer>,
    hub: Arc<ProviderSessionEventHub>,
    hub_endpoint: message_board::SessionEndpointRef,
    clock: Arc<dyn RuntimeClock>,
) -> Result<Vec<(ExternalProviderRuntime, ProfileLaunch)>, PoolError> {
    let Some(root) = binding.antigravity_root.clone() else {
        return Err(PoolError::Unavailable);
    };
    let cli = Arc::new(NativeAntigravityCli {
        executable: binding.launch.executable.clone(),
    });
    let probes: Arc<dyn AntigravityCliPort> = cli.clone();
    #[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
    let probes: Arc<dyn AntigravityCliPort> = if let Some(principal) = &binding.fixture_principal {
        Arc::new(EnrolledFixture(principal.clone()))
    } else {
        probes
    };
    let pool = AntigravityAccountPool::open(root.clone(), clock.clone(), probes).await?;
    let mut db = store.lock().await;
    let unavailable = |_| PoolError::Unavailable;
    let active = db.active_account_switches().await.map_err(unavailable)?;
    let sessions = db.list_sessions(endpoint).await.map_err(unavailable)?;
    drop(db);
    let mut shared_app_data_dir = binding.antigravity_shared_app_data_dir.clone();
    if active.iter().any(|(_, id, _)| id == "antigravity-local") {
        tracing::warn!("Deferring Antigravity links during switch recovery");
        shared_app_data_dir = None;
    }
    let homes = pool.accounts().map(|a| a.profile_home.path());
    let allow_linking = shared_app_data_dir
        .as_deref()
        .is_some_and(|dir| !any_profile_has_unmigrated_data(homes, dir));
    if shared_app_data_dir.is_some() && !allow_linking {
        tracing::warn!("Deferring Antigravity links while an enrolled profile has unmigrated data");
    }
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
        allow_linking,
        shared_app_data_dir,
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
            starter.launch_profile(id).await
        }
        .await;
        match result {
            Ok(runtime) => started.push((
                runtime,
                ProfileLaunch {
                    pool: pool.clone(),
                    id,
                    revision: boot_revision,
                    starter: starter.clone(),
                },
            )),
            Err(error) => {
                tracing::warn!(%error,"native profile not ready");
                pool.retire_at_boot(id, boot_revision)?
            }
        }
    }
    Ok(started)
}

#[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
#[path = "antigravity_startup/profile_test_support.rs"]
mod profile_test_support;
#[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
use profile_test_support::EnrolledFixture;
