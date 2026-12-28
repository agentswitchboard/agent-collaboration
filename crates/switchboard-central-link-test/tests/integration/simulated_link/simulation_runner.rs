//! Run the native Central and Mac fixtures on one manual clock and network.

use collaboration_central_tokio::test_support::start_session_link_fixture;
use router_clock::{ManualClock, RuntimeClock};
use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use switchboard_machine_core_store::MachineLocalStore;
use tokio::sync::watch;

use super::{CENTRAL, MAC, MachineLinkFixture, PacketFlight, SocketFrameTrace, serve_central};

pub(super) struct SimulationConfig {
    pub(super) seed: u64,
    pub(super) duration: Duration,
    pub(super) clock: Arc<ManualClock>,
    pub(super) trace: Option<SocketFrameTrace>,
}

/// Prepares Central and Mac SQLite stores on an outer Tokio runtime before
/// entering Turmoil so migrations and provisioning never burn simulated steps.
/// Central's stores and alarm task reopen inside `CENTRAL`'s simulated runtime
/// while the outer runtime stays alive for the fixture's key server.
pub(super) fn run_central_simulation<Prepare, Preparing, Case, Running, Drive, FormatError>(
    config: SimulationConfig,
    prepare_stores: Prepare,
    case: Case,
    drive: Drive,
    format_error: FormatError,
) where
    Prepare: FnOnce(&MachineLinkFixture) -> Preparing,
    Preparing: Future<Output = ()>,
    Case: FnOnce(Arc<ManualClock>, Arc<MachineLinkFixture>) -> Running + 'static,
    Running: Future<Output = ()> + 'static,
    Drive: FnOnce(&mut turmoil::Sim<'_>) -> turmoil::Result,
    FormatError: FnOnce(&turmoil::Result) -> String,
{
    let SimulationConfig {
        seed,
        duration,
        clock,
        trace,
    } = config;
    let outer_runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let fixture = outer_runtime.block_on(async {
        let mut fixture = start_session_link_fixture(clock.clone()).await.unwrap();
        prepare_stores(&fixture).await;
        fixture.release_stores().await.unwrap();
        fixture
    });
    let fixture_slot = Arc::new(Mutex::new(Some(fixture)));
    let mut simulation = turmoil::Builder::new()
        .enable_tokio_io()
        .rng_seed(seed)
        .simulation_duration(duration)
        .build();
    let (ready, mut central) = watch::channel(None);
    let (stop, stopped) = watch::channel(false);
    let (closed, mut central_closed) = watch::channel(false);
    simulation.host(CENTRAL, {
        let clock = clock.clone();
        let fixture_slot = fixture_slot.clone();
        move || {
            serve_central(
                clock.clone(),
                trace.clone(),
                fixture_slot.clone(),
                ready.clone(),
                stopped.clone(),
                closed.clone(),
            )
        }
    });
    simulation.client(MAC, async move {
        let fixture = central.wait_for(Option::is_some).await?.clone().unwrap();
        case(clock, fixture).await;
        stop.send_replace(true);
        let _ = central_closed.wait_for(|closed| *closed).await?;
        Ok(())
    });
    let outcome = drive(&mut simulation);
    assert!(outcome.is_ok(), "{}", format_error(&outcome));
    drop(simulation);
    if let Some(fixture) = fixture_slot.lock().unwrap().take() {
        outer_runtime.block_on(async { fixture.close().await.unwrap() });
    }
}

pub(super) fn run_simulation<Case, Running>(
    seed: u64,
    clock: Arc<ManualClock>,
    network: PacketFlight,
    trace: Option<SocketFrameTrace>,
    case: Case,
) where
    Case: FnOnce(Arc<ManualClock>, PacketFlight, Arc<MachineLinkFixture>) -> Running + 'static,
    Running: Future<Output = ()> + 'static,
{
    let case_network = network.clone();
    let drive_clock = clock.clone();
    let drive_network = network.clone();
    let error_clock = clock.clone();
    run_central_simulation(
        SimulationConfig {
            seed,
            duration: Duration::from_secs(120),
            clock,
            trace,
        },
        |fixture| {
            let custody_db = fixture.root_path().join("simulated-custody.sqlite");
            async move {
                let store = MachineLocalStore::open(&custody_db).await.unwrap();
                store.close().await.unwrap();
            }
        },
        move |clock, fixture| case(clock, case_network, fixture),
        move |simulation| drive_network.run(simulation, &drive_clock),
        move |outcome| {
            format!(
                "seed {seed}: {outcome:?} at {:?}, message wire: {:?}",
                error_clock.monotonic_now(),
                network
                    .frames()
                    .iter()
                    .map(|frame| (frame.kind, frame.connection_port, frame.sent_at))
                    .collect::<Vec<_>>()
            )
        },
    );
}
