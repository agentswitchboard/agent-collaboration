//! Ordered router and app-server startup convergence with retained-child cleanup.

use super::{
    AppServerChild, AppServerLaunchPlan, AppServerReadiness, ChildCommandSpec, HostConfig,
    HostError, RouterChild, RouterCondition, RouterProbeError, RouterProbeResult,
};
use crate::router_compatibility::probe_router_with_clock;
use codex_router_secret_store::{
    file_backend::FileSecretStore,
    local_router_token::{LocalRouterTokenError, LocalRouterTokenService},
};
use router_clock::RuntimeClock;
use std::{path::Path, time::Duration};

const ROUTER_READINESS_RETRY: Duration = Duration::from_millis(20);

pub(super) async fn start_router(
    config: &HostConfig,
    router_command: Option<&ChildCommandSpec>,
    clock: &dyn RuntimeClock,
    #[cfg(test)] first_retry: Option<tokio::sync::oneshot::Sender<()>>,
) -> Result<(RouterCondition, Option<RouterChild>), HostError> {
    start_router_with_executable(
        config,
        router_command.map(|command| (command, command.executable())),
        clock,
        #[cfg(test)]
        first_retry,
    )
    .await
}

/// Starts a Router child strictly from a [`VerifiedRouterExecutable`] produced by
/// `select_verified_router_executable`. Used on recovery/restore paths so no unchecked
/// path can ever be spawned.
pub(super) async fn start_verified_router(
    config: &HostConfig,
    router_command: &ChildCommandSpec,
    verified: &super::host_restart_executable::VerifiedRouterExecutable,
    clock: &dyn RuntimeClock,
) -> Result<(RouterCondition, Option<RouterChild>), HostError> {
    start_router_with_executable(
        config,
        Some((router_command, verified.launch_path())),
        clock,
        #[cfg(test)]
        None,
    )
    .await
}

async fn start_router_with_executable(
    config: &HostConfig,
    router_launch: Option<(&ChildCommandSpec, &Path)>,
    clock: &dyn RuntimeClock,
    #[cfg(test)] first_retry: Option<tokio::sync::oneshot::Sender<()>>,
) -> Result<(RouterCondition, Option<RouterChild>), HostError> {
    let started_at = clock.monotonic_now();
    match probe_router_with_clock(
        config.router_endpoint(),
        config.deadlines().router_start(),
        clock,
    )
    .await?
    {
        RouterProbeResult::Compatible => {
            crate::debug_readiness_timing::record_with_clock("routerReady", started_at, clock);
            Ok((RouterCondition::ExternalReachable, None))
        }
        RouterProbeResult::AuthenticationRequired => Err(HostError::RouterAuthenticationRequired),
        RouterProbeResult::Incompatible => Err(HostError::RouterIncompatible),
        RouterProbeResult::Unavailable => {
            let (command, launch_path) = router_launch.ok_or(HostError::RouterUnavailable)?;
            let secret_root = config
                .coordination_paths()
                .router_secret_root()
                .ok_or(HostError::RouterSecretRootUnavailable)?;
            provision_local_router_token(&secret_root)?;
            crate::router_credential_migration::migrate_before_router_spawn(&secret_root).await;
            let mut command = command.command_for_executable(launch_path);
            let mut child = RouterChild::spawn(&mut command)?;
            #[cfg(debug_assertions)]
            let readiness_started = clock.monotonic_now();
            let probe_result = match await_router_readiness(
                config.router_endpoint(),
                config.deadlines().router_start(),
                clock,
                #[cfg(test)]
                first_retry,
            )
            .await
            {
                Ok(result) => {
                    #[cfg(debug_assertions)]
                    record_router_startup_observation(
                        &mut child,
                        clock
                            .monotonic_now()
                            .saturating_duration_since(readiness_started),
                        Some(result),
                    );
                    result
                }
                Err(error) => {
                    #[cfg(debug_assertions)]
                    record_router_startup_observation(
                        &mut child,
                        clock
                            .monotonic_now()
                            .saturating_duration_since(readiness_started),
                        None,
                    );
                    let _shutdown_outcome = child.shutdown().await?;
                    return Err(HostError::RouterProbe(error));
                }
            };
            match probe_result {
                RouterProbeResult::Compatible => {
                    crate::debug_readiness_timing::record_with_clock(
                        "routerReady",
                        started_at,
                        clock,
                    );
                    Ok((RouterCondition::OwnedReachable, Some(child)))
                }
                RouterProbeResult::AuthenticationRequired => {
                    let _shutdown_outcome = child.shutdown().await?;
                    Err(HostError::RouterAuthenticationRequired)
                }
                RouterProbeResult::Incompatible => {
                    let _shutdown_outcome = child.shutdown().await?;
                    Err(HostError::RouterIncompatible)
                }
                RouterProbeResult::Unavailable => {
                    let _shutdown_outcome = child.shutdown().await?;
                    Err(HostError::RouterUnavailable)
                }
            }
        }
    }
}

#[cfg(debug_assertions)]
fn record_router_startup_observation(
    child: &mut RouterChild,
    elapsed: Duration,
    readiness: Option<RouterProbeResult>,
) {
    use std::os::unix::process::ExitStatusExt;
    let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    let child_pid = child.process_id();
    match child.observe_startup_status() {
        Ok(Some(status)) => tracing::debug!(target: "codex_router_host::startup_diagnostics", {
            event.name = "codex_router.host.router_startup_child",
            stage = "router_readiness",
            child_state = "exited",
            child_pid,
            exit_code = ?status.code(),
            exit_signal = ?status.signal(),
            readiness = ?readiness,
            elapsed_ms,
            }, "Observed retained Router child"
        ),
        Ok(None) => tracing::debug!(target: "codex_router_host::startup_diagnostics", {
            event.name = "codex_router.host.router_startup_child",
            stage = "router_readiness",
            child_state = "running",
            child_pid,
            readiness = ?readiness,
            elapsed_ms,
            }, "Observed retained Router child"
        ),
        Err(_) => tracing::debug!(target: "codex_router_host::startup_diagnostics", {
            event.name = "codex_router.host.router_startup_child",
            stage = "router_readiness",
            child_state = "observation_failed",
            child_pid,
            readiness = ?readiness,
            elapsed_ms,
            }, "Retained Router status unavailable"
        ),
    }
}

fn provision_local_router_token(secret_root: &Path) -> Result<(), LocalRouterTokenError> {
    let store = FileSecretStore::open(secret_root)?;
    LocalRouterTokenService::new(store).ensure_local_token(secret_root)?;
    Ok(())
}

async fn await_router_readiness(
    endpoint: std::net::SocketAddr,
    deadline: Duration,
    clock: &dyn RuntimeClock,
    #[cfg(test)] mut first_retry: Option<tokio::sync::oneshot::Sender<()>>,
) -> Result<RouterProbeResult, RouterProbeError> {
    let deadline_at = clock.monotonic_now().after(deadline);
    loop {
        let now = clock.monotonic_now();
        if now >= deadline_at {
            return Ok(RouterProbeResult::Unavailable);
        }
        match probe_router_with_clock(endpoint, deadline_at.saturating_duration_since(now), clock)
            .await?
        {
            RouterProbeResult::Unavailable => {
                #[cfg(test)]
                if let Some(first_retry) = first_retry.take() {
                    let _fixture_gone = first_retry.send(());
                }
                let retry_at = deadline_at.min(clock.monotonic_now().after(ROUTER_READINESS_RETRY));
                clock.sleep_until(retry_at).await;
            }
            terminal => return Ok(terminal),
        }
    }
}

pub(super) async fn start_app_server(
    config: &HostConfig,
    mut launch_plan: AppServerLaunchPlan,
    clock: &dyn RuntimeClock,
) -> Result<(AppServerChild, AppServerReadiness), HostError> {
    let started_at = std::time::Instant::now();
    let spawn_started_at = std::time::Instant::now();
    let mut child = launch_plan.spawn()?;
    crate::record_debug_readiness_timing("appServerSpawn", spawn_started_at);
    let readiness = child
        .await_readiness(
            config.app_server_socket(),
            config.deadlines().app_server_start(),
            config.deadlines().remote_control(),
            clock,
        )
        .await;
    match readiness {
        Ok(readiness) => {
            // Schema export is optional and runs only after the native socket is accepting.
            // A failed export retains raw-native access without delaying socket startup.
            launch_plan.prepare_schema().await;
            child.set_schema_export(launch_plan.prepared_schema_export());
            crate::record_debug_readiness_timing("appServerSpawnAndReady", started_at);
            Ok((child, readiness))
        }
        Err(readiness_error) => {
            let _shutdown_outcome = child.shutdown().await?;
            Err(HostError::AppServerReadiness(readiness_error))
        }
    }
}

pub(super) async fn shutdown_owned_router_after_startup_failure(
    router: &mut Option<RouterChild>,
) -> Result<(), HostError> {
    if let Some(child) = router.as_mut() {
        let _shutdown_outcome = child.shutdown().await?;
    }
    Ok(())
}

#[cfg(test)]
#[cfg(debug_assertions)]
#[path = "startup_diagnostic_tests.rs"]
mod diagnostic_tests;

#[cfg(test)]
#[path = "startup_convergence_test.rs"]
mod tests;
