//! Run the native Central and Mac fixtures on one manual clock and network.

use router_clock::{ManualClock, RuntimeClock};
use std::{future::Future, sync::Arc, time::Duration};
use tokio::sync::watch;

use super::{CENTRAL, MAC, MachineLinkFixture, PacketFlight, SocketFrameTrace, serve_central};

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
    let mut simulation = turmoil::Builder::new()
        .enable_tokio_io()
        .rng_seed(seed)
        .simulation_duration(Duration::from_secs(120))
        .build();
    let (ready, mut central) = watch::channel(None);
    let (stop, stopped) = watch::channel(false);
    let (closed, mut central_closed) = watch::channel(false);
    simulation.host(CENTRAL, {
        let clock = clock.clone();
        move || {
            serve_central(
                clock.clone(),
                trace.clone(),
                ready.clone(),
                stopped.clone(),
                closed.clone(),
            )
        }
    });
    simulation.client(MAC, {
        let clock = clock.clone();
        let network = network.clone();
        async move {
            let fixture = central.wait_for(Option::is_some).await?.clone().unwrap();
            case(clock, network, fixture).await;
            stop.send_replace(true);
            let _ = central_closed.wait_for(|closed| *closed).await?;
            Ok(())
        }
    });
    let outcome = network.run(&mut simulation, &clock);
    assert!(
        outcome.is_ok(),
        "seed {seed}: {outcome:?} at {:?}, message wire: {:?}",
        clock.monotonic_now(),
        network
            .frames()
            .iter()
            .map(|frame| (frame.kind, frame.connection_port, frame.sent_at))
            .collect::<Vec<_>>()
    );
}
