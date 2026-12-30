//! Exercise rotation at the real message supervisor and registered Tokio link.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::*;
use switchboard_machine_enrollment::{
    BindingGeneration, CredentialStore, CredentialStoreError, EnrollmentBinding, EnrollmentKey,
    KeyedEnrollment, RefreshAnswer, RefreshCredential, RefreshSource, StoreDurability,
    StoredEnrollment,
};
use switchboard_machine_enrollment_store::MachineEnrollmentStore;
use switchboard_message_system::test_support::start_with_rotation_store;

#[derive(Clone)]
struct CountRefresh {
    sign_in: FixtureRefresh,
    calls: Arc<AtomicUsize>,
}

impl RefreshSource for CountRefresh {
    async fn refresh(&self, credential: &RefreshCredential) -> RefreshAnswer {
        assert_eq!(
            self.calls.fetch_add(1, Ordering::SeqCst),
            0,
            "reused the old machine login"
        );
        self.sign_in.refresh(credential).await
    }
}

#[derive(Clone)]
struct BusyWriter {
    store: MachineEnrollmentStore,
    blocked: Arc<AtomicBool>,
    attempts: mpsc::UnboundedSender<()>,
    reads: mpsc::UnboundedSender<()>,
}

impl CredentialStore for BusyWriter {
    fn durability(&self) -> StoreDurability {
        self.store.durability()
    }
    async fn read(&self) -> Result<StoredEnrollment, CredentialStoreError> {
        self.store.read().await
    }
    async fn read_for_key(
        &self,
        key: &EnrollmentKey,
    ) -> Result<KeyedEnrollment, CredentialStoreError> {
        let snapshot = self.store.read_for_key(key).await?;
        self.reads.send(()).unwrap();
        Ok(snapshot)
    }
    async fn read_metadata(&self) -> Result<EnrollmentMetadata, CredentialStoreError> {
        self.store.read_metadata().await
    }
    async fn replace(
        &self,
        expected: BindingGeneration,
        binding: &EnrollmentBinding,
    ) -> Result<ConditionalWrite, CredentialStoreError> {
        self.attempts.send(()).unwrap();
        if self.blocked.load(Ordering::SeqCst) {
            return Err(CredentialStoreError::Replace);
        }
        self.store.replace(expected, binding).await
    }
    async fn remove(
        &self,
        expected: BindingGeneration,
        why: EnrollmentEnd,
    ) -> Result<ConditionalWrite, CredentialStoreError> {
        self.store.remove(expected, why).await
    }
    async fn mark_unusable(
        &self,
        expected: BindingGeneration,
        why: EnrollmentEnd,
    ) -> Result<ConditionalWrite, CredentialStoreError> {
        self.store.mark_unusable(expected, why).await
    }
}

#[tokio::test]
async fn driver_panic_joins_the_unsaved_rotation_past_the_lease_cutoff() {
    restart_during_rotation(false).await;
}

#[tokio::test]
async fn final_close_joins_the_unsaved_rotation_without_leaving_a_writer() {
    restart_during_rotation(true).await;
}

async fn restart_during_rotation(close_while_busy: bool) {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_machine_link_fixture(clock.clone()).await.unwrap();
    let root = central.root_path().join("rotating-mac");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let machine = load_or_create_machine_id(&root, clock.utc_now().timestamp_millis())
        .await
        .unwrap();
    let store = open_fixture_store(&root, machine.clone(), clock.clone()).await;
    let (enrollment_id, bearer) = grant_at_central(
        &central,
        &machine,
        "019f0000-0000-7000-8000-00000000cd12".parse().unwrap(),
    )
    .await;
    write_fixture_enrollment(
        &store,
        machine.clone(),
        central.organization_id.as_str().parse().unwrap(),
        enrollment_id,
    )
    .await;
    let address = central
        .url(central.organization_id.as_str())
        .replacen("http://", "ws://", 1);
    let (events, _events) = mpsc::unbounded_channel();
    let (discovery, _discovery) = mpsc::unbounded_channel();
    let (attempts, mut writes) = mpsc::unbounded_channel();
    let (reads, mut observed_reads) = mpsc::unbounded_channel();
    let blocked = Arc::new(AtomicBool::new(true));
    let writer = BusyWriter {
        store: store.clone(),
        blocked: blocked.clone(),
        attempts,
        reads,
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let (crash, crashes) = watch::channel(false);
    let generations = Arc::new(AtomicUsize::new(0));
    let started = generations.clone();
    let system = start_with_rotation_store(
        MessageRoots::new(root.clone(), root.join("secrets")),
        machine,
        (store.clone(), writer),
        clock.clone(),
        Arc::new(KnownRecipient("recipient".parse().unwrap())),
        events_without_reads(Arc::new(RecordCustody(events))),
        LinkFixture {
            discovery: FixtureDiscovery(discovery),
            refresh: CountRefresh {
                sign_in: FixtureRefresh {
                    enrollment_id,
                    bearer,
                },
                calls: calls.clone(),
            },
            run_driver: move |mut driver: LinkDriver<_, _>| {
                let first = started.fetch_add(1, Ordering::SeqCst) == 0;
                let mut crashes = crashes.clone();
                let address = address.clone();
                async move {
                    let binding = driver
                        .settings
                        .wait_for(|s| s.address.is_ok())
                        .await
                        .unwrap()
                        .binding
                        .clone();
                    let (_settings, rx) = watch::channel(DriverSettings {
                        binding,
                        address: DialAddress::test_loopback(&address),
                    });
                    driver.settings = rx;
                    tokio::select! {
                        _=crashes.changed(), if first=>panic!("fixture driver panic"),
                        ()=Box::pin(driver.run())=>{}
                    }
                }
            },
        },
    );
    let mut status = system.status();
    let epoch = clock.monotonic_now();
    let tick = |seconds| epoch.after(Duration::from_secs(seconds));
    observed_reads.recv().await.unwrap();
    writes.recv().await.unwrap();
    clock.not_due_check_now(tick(1)).await;
    crash.send_replace(true);
    observe_status(&mut status, Status::Stopping).await;
    // The driver, custody and settings stop before the lease adapter. Wait
    // for the adapter's own five-second cutoff before advancing through it.
    // Both supervisor and adapter must have armed the cutoff. An earlier
    // component may already have registered and dropped a wait at t=5.
    while clock
        .active_waits()
        .iter()
        .filter(|wait| wait.deadline == tick(5) && wait.first_polled_at.is_some())
        .count()
        < 2
    {
        tokio::task::yield_now().await;
    }
    for (advance, next) in [(1, 3), (2, 7)] {
        clock.advance(Duration::from_secs(advance)).unwrap();
        writes.recv().await.unwrap();
        clock.not_due_check_now(tick(next)).await;
    }
    clock.advance(Duration::from_secs(2)).unwrap();
    observe_status(&mut status, Status::Restarting).await;
    clock.not_due_check_now(tick(10)).await;
    clock.advance(Duration::from_secs(2)).unwrap();
    writes.recv().await.unwrap();
    clock.not_due_check_now(tick(15)).await;
    clock.advance(Duration::from_secs(3)).unwrap();
    observed_reads.recv().await.unwrap();
    assert_eq!(generations.load(Ordering::SeqCst), 2);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(
        matches!(store.read().await.unwrap(), StoredEnrollment::Active(before)
            if before.generation.get() == 1),
        "the original enrollment must remain active while the write is blocked"
    );
    if close_while_busy {
        assert_eq!(system.close().await, CloseReport::Closed);
        assert!(
            writes.is_closed(),
            "rotation still owns the store after close"
        );
    } else {
        clock.advance(Duration::from_secs(2)).unwrap();
        blocked.store(false, Ordering::SeqCst);
        clock.advance(Duration::from_secs(3)).unwrap();
        writes.recv().await.unwrap();
        observe_status(&mut status, Status::Connected).await;
        assert!(
            matches!(store.read().await.unwrap(), StoredEnrollment::Active(saved)
                if saved.generation.get() == 2
                    && saved.credential.refresh_token.expose_secret() == "fixture-rotated-refresh"),
            "the replacement must contain the rotated credential at generation two"
        );
        assert_eq!(system.close().await, CloseReport::Closed);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    central.close().await.unwrap();
}
