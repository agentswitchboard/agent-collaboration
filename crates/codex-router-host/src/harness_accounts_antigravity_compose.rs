//! Composes the Antigravity adapter and its door fence over the Host clock and the
//! harness custody. It depends on nothing else in the Host, so both the composition
//! root and the Antigravity session wiring can use it without a module cycle.
use antigravity_account_adapter::{
    AntigravityAccountAdapter, AntigravityClock, AntigravitySessionCoordinator, ClockSleep,
    NativeAntigravityCli,
};
use router_clock::RuntimeClock;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use switchboard_credential_custody::{CustodyStoreId, SecretCustodyBackend};

pub(crate) type AntigravityAdapter = AntigravityAccountAdapter<NativeAntigravityCli>;

pub(crate) type AntigravityCoordinator = AntigravitySessionCoordinator<NativeAntigravityCli>;

/// The Host's runtime clock behind the adapter's chrono-free clock port.
pub(crate) struct RuntimeClockPort(pub(crate) Arc<dyn RuntimeClock>);
impl AntigravityClock for RuntimeClockPort {
    fn now_ms(&self) -> i64 {
        self.0.utc_now().timestamp_millis()
    }
    fn sleep_for(&self, delay: Duration) -> ClockSleep<'_> {
        self.0.sleep_for(delay)
    }
}

/// The adapter and its door fence, sharing the Host clock and the harness custody.
pub(crate) fn compose_antigravity(
    root: &Path,
    default_gemini_dir: PathBuf,
    router: Option<switchboard_harness_baseline::RouterEndpoints>,
    ambient: Vec<(String, String)>,
    clock: Arc<dyn RuntimeClock>,
    custody: Arc<dyn SecretCustodyBackend>,
    store: CustodyStoreId,
) -> std::io::Result<AntigravityCoordinator> {
    let clock: Arc<dyn AntigravityClock> = Arc::new(RuntimeClockPort(clock));

    let adapter = AntigravityAdapter::for_router_root(
        root,
        default_gemini_dir,
        NativeAntigravityCli::pending_provider_startup(
            clock.clone(),
            Duration::from_secs(10),
            ambient,
        ),
        custody,
        store,
        clock.clone(),
    )
    .map_err(std::io::Error::other)?
    .with_router(router);
    Ok(AntigravitySessionCoordinator::new(
        adapter,
        clock,
        Duration::from_secs(1),
    ))
}
