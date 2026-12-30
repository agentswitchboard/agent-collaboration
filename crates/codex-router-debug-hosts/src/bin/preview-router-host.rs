//! One isolated preview Mac (staging/DEL-11): the whole Host, enrolled by the real device login
//! against a loopback Sign-in and linked to a loopback Central. No release build has it.
//!
//! A fresh run prints `deviceCode` while waiting for approval. Both modes announce `ready`
//! once the service and Central link are live.

#[path = "preview_router_host/launch_options.rs"]
mod launch_options;
#[path = "preview_router_host/loopback_enrollment.rs"]
mod loopback_enrollment;
#[path = "preview_router_host/runtime_setup.rs"]
mod runtime_setup;

use clap::Parser as _;
use codex_router_host::{
    HostCoordinationPaths, HostExit, HostInstance, HostRuntime, ManagedUpdateInputs,
    router_collaboration_directory,
};
use collaboration_protocol::{ServiceManifest, UuidIdentity};
use launch_options::{Arguments, InheritedEnvironment, PreviewLaunch};
use loopback_enrollment::LinkReadiness;
use router_clock::RuntimeClock;
use serde::Serialize;
use std::{io::Write as _, path::Path, sync::Arc, time::Duration};
use tokio::sync::watch;
use workspace_ids::MachineId;

type PreviewResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const READY_LIMIT: Duration = Duration::from_secs(120);
const MANIFEST_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Serialize)]
#[serde(
    tag = "event",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum LauncherEvent<'event> {
    DeviceCode {
        user_code: &'event str,
        verification_link: &'event str,
        machine_id: &'event MachineId,
    },
    Ready {
        machine_id: &'event MachineId,
        service_id: &'event UuidIdentity,
        mcp_port: u16,
        router_port: u16,
        child_pids: Vec<u32>,
    },
}

fn announce(event: &LauncherEvent<'_>) -> std::io::Result<()> {
    let mut output = std::io::stdout().lock();
    writeln!(output, "{}", serde_json::to_string(event)?)?;
    output.flush()
}

/// Installs the post-quantum TLS provider before the Tokio runtime exists.
fn main() -> PreviewResult<()> {
    switchboard_outbound_tls::install_post_quantum_tls_provider()?;
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .try_init()?;
    let launch = Arguments::parse().validate(&InheritedEnvironment::read()?)?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(Box::pin(run_preview_mac(launch)))
}

async fn run_preview_mac(launch: PreviewLaunch) -> PreviewResult<()> {
    let clock: Arc<dyn RuntimeClock> = Arc::new(router_clock::SystemRuntimeClock::new());
    let (prepared, mac) = if launch.resume {
        let prepared = runtime_setup::prepare_root_resume(&launch.router_root)?;
        let mac = Box::pin(loopback_enrollment::resume(
            &launch,
            prepared.custody.clone(),
            clock.clone(),
        ))
        .await?;
        (prepared, mac)
    } else {
        let prepared = runtime_setup::prepare_root(&launch.router_root)?;
        runtime_setup::write_codex_login(&launch)?;
        let mac = Box::pin(loopback_enrollment::enroll(
            &launch,
            prepared.custody.clone(),
            clock.clone(),
            |machine_id, instructions| {
                announce(&LauncherEvent::DeviceCode {
                    user_code: &instructions.user_code,
                    verification_link: instructions.verification_link.as_str(),
                    machine_id,
                })
            },
        ))
        .await?;
        (prepared, mac)
    };
    let instance =
        HostInstance::acquire(HostCoordinationPaths::for_router_root(&launch.router_root))?;
    let (started, link) = watch::channel(None);
    let (config, children) = Box::pin(runtime_setup::compose_host(
        &launch,
        &mac,
        prepared.custody.clone(),
        started,
    ))
    .await?;
    // No replacement command: a preview tests the build it was started from.
    let mut host = Box::pin(HostRuntime::run_acquired(
        config,
        children,
        ManagedUpdateInputs::production(),
        instance,
    ));
    let ready = Box::pin(router_clock::timeout(
        clock.as_ref(),
        READY_LIMIT,
        announce_ready(&launch, &mac.machine_id, link, clock.as_ref()),
    ));
    let announced = tokio::select! {
        exit = &mut host => return Err(format!("the Host ended before it was ready: {:?}", exit.map(|_: HostExit| ())).into()),
        announced = ready => announced.map_err(Into::into).and_then(std::convert::identity),
    };
    if announced.is_err() {
        // The Host owns its children and stops them on its own signal path.
        rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::TERM)?;
    }
    host.await?;
    announced
}

async fn announce_ready(
    launch: &PreviewLaunch,
    machine_id: &MachineId,
    mut link: watch::Receiver<Option<LinkReadiness>>,
    clock: &dyn RuntimeClock,
) -> PreviewResult<()> {
    let readiness = link
        .wait_for(Option::is_some)
        .await?
        .clone()
        .ok_or("the message system did not start")?;
    readiness.registered().await?;
    let manifest =
        published_manifest(&router_collaboration_directory(&launch.router_root), clock).await?;
    announce(&LauncherEvent::Ready {
        machine_id,
        service_id: &manifest.service_id,
        mcp_port: launch.mcp_bind.port(),
        router_port: launch.port,
        child_pids: child_process_ids().await?,
    })?;
    Ok(())
}

/// The Host publishes its manifest once its listeners serve.
async fn published_manifest(
    service_directory: &Path,
    clock: &dyn RuntimeClock,
) -> PreviewResult<ServiceManifest> {
    let path = service_directory.join("service.json");
    loop {
        match tokio::fs::read(&path).await {
            Ok(bytes) => return Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                clock
                    .sleep_until(clock.monotonic_now().after(MANIFEST_INTERVAL))
                    .await;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// The proxy and the Codex app-server that this Host started.
async fn child_process_ids() -> PreviewResult<Vec<u32>> {
    let listing = tokio::process::Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,comm="])
        .output()
        .await?;
    if !listing.status.success() {
        return Err("ps could not list this Host's children".into());
    }
    Ok(children_in(
        &String::from_utf8_lossy(&listing.stdout),
        std::process::id(),
    ))
}

fn children_in(listing: &str, parent: u32) -> Vec<u32> {
    listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let child: u32 = fields.next()?.parse().ok()?;
            let its_parent: u32 = fields.next()?.parse().ok()?;
            // `ps` lists itself; it is gone before the event is read.
            (its_parent == parent && fields.next() != Some("/bin/ps")).then_some(child)
        })
        .collect()
}

#[cfg(test)]
#[path = "preview_router_host/launcher_event_test.rs"]
mod tests;
