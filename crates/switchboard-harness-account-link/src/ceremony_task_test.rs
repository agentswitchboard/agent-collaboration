//! Drive the actual ceremony tasks, account store and custody over a registered
//! in-memory call lane. The sign-in port controls child completion and cleanup.
use super::*;
use central_link_protocol::{
    CentralCall, CentralLinkRpc, harness_accounts_mac_rpc::*, person_link_rpc::*,
};
use futures_util::future::BoxFuture;
use router_clock::{ManualClock, RuntimeClock};
use serde_json::json;
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};
use switchboard_account_contracts::*;
use switchboard_account_store::AccountStore;
use switchboard_central_link::central_call_lane::CentralCallHandle;
use switchboard_credential_custody::{
    CustodyStoreId, MachineHandoffSigningKey, MemorySecretCustodyBackend, OnboardingSecretPlaintext,
};
use switchboard_message_system::{
    CentralWorkPort, EnrollmentPair, WorkLinkEnrollment,
    harness_accounts::{AccountRegistration, HarnessAccountCallPort},
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const ID: &str = "019f0000-0000-7000-8000-000000000001";
fn entropy() -> Result<[u8; 10], AdapterPortError> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let mut bytes = [0; 10];
    let seq = SEQUENCE.fetch_add(1, Ordering::SeqCst).to_be_bytes();
    bytes
        .get_mut(2..)
        .expect("eight bytes")
        .copy_from_slice(&seq);
    Ok(bytes)
}
#[derive(Default)]
struct Controls {
    snapshots: counting::Probe,
    live: AtomicUsize,
    started: AtomicUsize,
    marked: Mutex<BTreeSet<AccountProfileId>>,
    marked_at_start: AtomicBool,
    discarded: Mutex<BTreeSet<AccountProfileId>>,
    hold: AtomicBool,
    failed: AtomicBool,
    release: Notify,
    sealed: Notify,
    hold_save: AtomicBool,
    saving: Notify,
    release_save: Notify,
    backend: Arc<MemorySecretCustodyBackend>,
}
struct Ports {
    clock: Arc<ManualClock>,
    store: AccountStore,
    controls: Arc<Controls>,
}
struct Child(Arc<Controls>, AccountProfileId, bool);
impl Drop for Child {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, Ordering::SeqCst);
    }
}
impl SignInSession for Child {
    fn finish(
        self: Box<Self>,
        secret: Option<OnboardingSecretPlaintext>,
        stop: CancellationToken,
    ) -> BoxFuture<'static, Result<SignInResult, Failure>> {
        Box::pin(async move {
            if secret.as_ref().map(|s| s.expose_secret())
                != if self.2 { None } else { Some("one-use") }
            {
                return Err(Failure::Rejected);
            }
            let restore = switchboard_credential_custody::SealedTokenRestore::capture(
                self.0.backend.clone(),
                self.1,
            )
            .expect("capture");
            write_token(&self.0, self.1, "replacement");
            self.0.sealed.notify_one();
            if self.0.failed.load(Ordering::SeqCst) {
                return Err(Failure::Unconfirmed);
            }
            let controls = self.0.clone();
            tokio::select! {
                ()=stop.cancelled()=>Err(Failure::Rejected),
                ()=self.0.release.notified()=>Ok(SignInResult{principal:LocalPrincipalDigest::try_from("local".to_owned()).expect("digest"),restore:Some(restore),save_guard:Box::pin(async move {
                    if controls.hold_save.load(Ordering::SeqCst) {
                        controls.saving.notify_one();
                        controls.release_save.notified().await;
                    }
                    Ok(None)
                })}),
            }
        })
    }
    fn cancel(self: Box<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async move { drop(self) })
    }
}

impl ProfileSignIn for Ports {
    fn mark_new_sign_in(&self, profile: &AccountProfile) -> Result<(), Failure> {
        self.controls
            .marked
            .lock()
            .map_err(|_| Failure::Start)?
            .insert(profile.profile_id)
            .then_some(())
            .ok_or(Failure::Start)
    }
    fn clear_new_sign_in(&self, profile: &AccountProfile) -> Result<(), Failure> {
        self.controls
            .marked
            .lock()
            .map_err(|_| Failure::Save)?
            .remove(&profile.profile_id)
            .then_some(())
            .ok_or(Failure::Save)
    }
    fn store(&self) -> &AccountStore {
        &self.store
    }
    fn start(
        &self,
        profile: AccountProfile,
        method: OnboardingMethod,
        _: CeremonyId,
    ) -> BoxFuture<'static, Started> {
        let controls = self.controls.clone();
        let marked = controls
            .marked
            .lock()
            .unwrap()
            .contains(&profile.profile_id);
        controls.marked_at_start.store(marked, Ordering::SeqCst);
        Box::pin(async move {
            controls.live.fetch_add(1, Ordering::SeqCst);
            controls.started.fetch_add(1, Ordering::SeqCst);
            let device = method == OnboardingMethod::DeviceCode;
            Ok((
                if device {
                    SignInPrompt::Device {
                        uri: "https://auth.openai.com/codex/device".into(),
                        code: zeroize::Zeroizing::new("TEST-1234".into()),
                    }
                } else {
                    SignInPrompt::Credential
                },
                Box::new(Child(controls, profile.profile_id, device)) as Box<dyn SignInSession>,
            ))
        })
    }
    fn discard(&self, profile: AccountProfile) -> BoxFuture<'static, Result<(), Failure>> {
        let controls = self.controls.clone();
        Box::pin(async move {
            controls
                .discarded
                .lock()
                .expect("discard map")
                .insert(profile.profile_id);
            if controls.hold.load(Ordering::SeqCst) {
                controls.release.notified().await;
            }
            Ok(())
        })
    }
    fn sync(
        &self,
        profile: AccountProfile,
    ) -> BoxFuture<'static, Result<WorkspaceResults, Failure>> {
        let controls = self.controls.clone();
        Box::pin(async move {
            let held = *controls
                .snapshots
                .hold_sync
                .lock()
                .map_err(|_| Failure::Sync)?;
            if held == Some(profile.profile_id) {
                controls.snapshots.release_sync.notified().await;
                return Err(Failure::Busy);
            }
            controls.snapshots.project(profile)
        })
    }
    fn snapshot<'a>(
        &'a self,
        request: PoolRequest<'a>,
        refresh: bool,
    ) -> BoxFuture<'a, Result<AccountPoolStatusSnapshot, Failure>> {
        Box::pin(async move {
            let probe = &self.controls.snapshots;
            if refresh && probe.hold_refresh.swap(false, Ordering::SeqCst) {
                probe.release_refresh.notified().await;
            }
            Ok(probe.sample(
                request.scope.clone(),
                refresh,
                self.clock.utc_now().timestamp_millis(),
            ))
        })
    }
}

#[path = "counting_lane_test.rs"]
mod counting;

struct Fixture {
    account: AccountLink,
    lane: CentralCallHandle,
    clock: Arc<ManualClock>,
    registration: AccountRegistration,
    controls: Arc<Controls>,
    public: String,
    settlements: BTreeSet<CeremonyIdWire>,
    _root: Arc<tempfile::TempDir>,
    traffic: counting::Traffic,
}
impl Fixture {
    async fn new() -> Self {
        Self::open(
            Arc::new(tempfile::tempdir().expect("root")),
            Arc::new(Controls::default()),
        )
        .await
    }

    async fn open(root: Arc<tempfile::TempDir>, controls: Arc<Controls>) -> Self {
        let clock = Arc::new(ManualClock::new(
            "2030-01-01T00:00:00Z".parse().expect("clock"),
        ));
        let ports = Arc::new(Ports {
            clock: clock.clone(),
            store: AccountStore::open(&root.path().join("store.sqlite"))
                .await
                .expect("store"),
            controls: controls.clone(),
        });
        let enrollment = WorkLinkEnrollment {
            organization_id: ID.to_owned().try_into().expect("org"),
            machine_id: ID.parse().expect("machine"),
            enrollment_id: ID.to_owned().try_into().expect("enrollment"),
        };
        let lane = CentralCallHandle::default();
        lane.open_fresh_link_for_test(clock.clone(), enrollment.clone())
            .expect("registered");
        let port = CentralWorkPort::for_registered_test_lane(
            lane.clone(),
            EnrollmentPair::new(
                ID.parse().expect("org"),
                "https://central.example/".parse().expect("url"),
            )
            .expect("pair"),
            enrollment.machine_id.clone(),
        );
        let registration = AccountRegistration {
            link: lane.registered_work_link().expect("link"),
            target: HarnessMachineTarget {
                machine_id: enrollment.machine_id.clone(),
                organization_id: enrollment.organization_id,
                enrollment_id: enrollment.enrollment_id,
                router_run_id: ID.parse().expect("run"),
            },
        };
        let key = MachineHandoffSigningKey::load_or_create(
            &MemorySecretCustodyBackend::default(),
            CustodyStoreId::generate(1).expect("store id"),
        )
        .expect("key");
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let public = STANDARD.encode(key.public_key_bytes());
        let account = AccountLink::new(
            ports,
            AccountEnrollment {
                machine: enrollment.machine_id,
                owner: ID.parse().expect("owner"),
                organization_id: ID.into(),
                enrollment_id: ID.into(),
            },
            root.path().into(),
            Arc::new(key),
            clock.clone(),
            entropy,
        );
        account.attach(port, CancellationToken::new());
        account.registration(Some(registration.clone()));
        let mut fixture = Self {
            account,
            lane,
            clock,
            registration,
            controls,
            public,
            settlements: BTreeSet::new(),
            _root: root,
            traffic: Default::default(),
        };
        let mut ready = fixture.account.0.ready.subscribe();
        while ready.borrow_and_update().is_none() {
            tokio::select! {
                changed = ready.changed() => changed.expect("the account link runs"),
                () = fixture.call_waiting() => {
                    fixture.pump();
                }
            }
        }
        fixture
    }

    /// The account store answers from another thread, so no number of loops tells how long a
    /// call may take; this waits for the call itself.
    async fn call_waiting(&self) {
        let attempt = self.registration.link.connection();
        self.lane.call_waiting_for_test(attempt).await;
    }

    fn pump(&mut self) -> Option<ReportMachineOnboardingChallenge> {
        let mut challenge = None;
        let attempt = self.registration.link.connection();
        if self.traffic.refuse_all {
            self.lane
                .take_and_settle_next_for_test(attempt, self.clock.clone(), |call| {
                    let key = match call {
                        CentralCall::PublishMachineHarnessSnapshot(r) => {
                            format!("{:?}", r.body.snapshot.harness)
                        }
                        CentralCall::SettleMachineOnboardingCeremony(r) => {
                            r.body.ceremony_id.as_str().to_owned()
                        }
                        _ => panic!("unexpected call during Central fault"),
                    };
                    *self.traffic.central_faults.entry(key).or_default() += 1;
                    central_link_protocol::TypedCallResult::Refused {
                        reason: central_link_protocol::LinkCallRefusal::CentralFault,
                    }
                });
            return None;
        }
        self.lane
            .take_and_answer_next_for_test(attempt, self.clock.clone(), |call| {
                macro_rules! accept {
                    ($entry:expr, $rpc:ident) => {
                        $rpc::reply(
                            serde_json::from_value(json!({
                                "target": $entry.target,
                                "body": {"result": "accepted"}
                            }))
                            .expect("typed acceptance"),
                        )
                    };
                }
                match call {
                    CentralCall::RegisterMachineHandoffKey(r) => {
                        self.traffic.keys += 1;
                        accept!(r, RegisterMachineHandoffKeyRpc)
                    }
                    CentralCall::PublishMachineHarnessSnapshot(r) => {
                        self.traffic.snapshots.push(r.body.snapshot.clone());
                        if std::mem::take(&mut self.traffic.drop_reply) {
                            // The lane ignores a mismatched reply. This leaves the
                            // flushed snapshot unanswered until its actual deadline.
                            accept!(r, RegisterMachineHandoffKeyRpc)
                        } else {
                            accept!(r, PublishMachineHarnessSnapshotRpc)
                        }
                    }
                    CentralCall::ReportWorkspaceExtensionProjection(r) => {
                        self.traffic.reports.push(r.body.projection.clone());
                        if self.traffic.silent {
                            accept!(r, RegisterMachineHandoffKeyRpc)
                        } else {
                            accept!(r, ReportWorkspaceExtensionProjectionRpc)
                        }
                    }
                    CentralCall::ReportMachineOnboardingChallenge(r) => {
                        challenge = Some(r.body.clone());
                        accept!(r, ReportMachineOnboardingChallengeRpc)
                    }
                    CentralCall::SettleMachineOnboardingCeremony(r) => {
                        self.traffic.settlement_attempts += 1;
                        if self.traffic.silent {
                            return accept!(r, RegisterMachineHandoffKeyRpc);
                        }
                        assert!(
                            self.settlements.insert(r.body.ceremony_id.clone()),
                            "duplicate settlement"
                        );
                        accept!(r, SettleMachineOnboardingCeremonyRpc)
                    }
                    _ => panic!("unexpected central call"),
                }
            });
        challenge
    }
    fn target(&self) -> HarnessMachineTarget {
        self.registration.target.clone()
    }
    fn begin(&self, n: u32) -> BeginMachineOnboarding {
        BeginMachineOnboarding {
            ceremony_id: format!("019f0000-0000-7000-8000-{n:012x}")
                .try_into()
                .expect("id"),
            harness: HarnessAccountKindWire::Claude,
            method: OnboardingMethodWire::SetupToken,
            profile_label: format!("fixture-{n}").try_into().expect("label"),
            target_profile_id: None,
            expires_at_ms: crate::wire_mapping::time(self.account.0.now() + 10000).expect("time"),
        }
    }
    async fn start(&mut self, n: u32) -> ReportMachineOnboardingChallenge {
        self.start_request(self.begin(n)).await
    }
    async fn start_request(
        &mut self,
        request: BeginMachineOnboarding,
    ) -> ReportMachineOnboardingChallenge {
        let new_profile = request.target_profile_id.is_none();
        assert!(matches!(
            self.account.begin(self.target(), request.clone()).await,
            Ok(BeginMachineOnboardingReply::Accepted {})
        ));
        assert!(matches!(
            self.account.begin(self.target(), request).await,
            Ok(BeginMachineOnboardingReply::Refused {
                reason: BeginMachineOnboardingRefusal::CeremonyAlreadyActive {}
            })
        ));
        loop {
            self.call_waiting().await;
            if let Some(report) = self.pump() {
                assert_eq!(
                    self.controls.marked_at_start.load(Ordering::SeqCst),
                    new_profile
                );
                return report;
            }
        }
    }
    async fn stop(self) {
        self.controls.hold.store(false, Ordering::SeqCst);
        self.controls.release.notify_waiters();
        self.account.shutdown().await;
        assert_eq!(self.controls.live.load(Ordering::SeqCst), 0);
        let saved = self
            .account
            .0
            .accounts
            .store()
            .list_profiles(AccountHarnessKind::Claude)
            .await
            .expect("saved rows");
        let discarded = self.controls.discarded.lock().expect("discard map");
        assert!(saved.iter().all(|p| !discarded.contains(&p.profile_id)));
    }
}

#[tokio::test]
async fn replacement_does_not_wait_for_discard_and_invalidates_the_old_key() {
    let mut f = Fixture::new().await;
    let first = f.start(1).await;
    let envelope = test_support::answer(&f.public, &first.challenge, "one-use")
        .expect("seal")
        .expect("envelope");
    f.controls.hold.store(true, Ordering::SeqCst);
    let before = f.clock.monotonic_now();
    let second = f.start(2).await;
    assert_eq!(before, f.clock.monotonic_now());
    assert!(matches!(
        f.account
            .submit(f.target(), SubmitMachineOnboardingEnvelope { envelope })
            .await,
        Ok(SubmitMachineOnboardingEnvelopeReply::Refused {
            reason: SubmitMachineOnboardingEnvelopeRefusal::CeremonyNotFound {}
        })
    ));
    assert!(matches!(
        f.account
            .cancel(
                f.target(),
                CancelMachineOnboarding {
                    ceremony_id: second.ceremony_id
                }
            )
            .await,
        Ok(CancelMachineOnboardingReply::Accepted {})
    ));
    f.stop().await;
}

#[test]
fn generated_ceremonies_leave_no_child_or_discarded_saved_profile() {
    use hegel::generators as gs;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let mut reached = BTreeSet::new();
    hegel::Hegel::new(|case| {
        let actions: Vec<_> = (0..case.draw(gs::integers::<u8>().min_value(2).max_value(10)))
            .map(|_| case.draw(gs::integers::<u8>().max_value(5)))
            .collect();
        runtime.block_on(async {
            let mut f = Fixture::new().await;
            let mut challenge = f.start(1).await;
            let mut serial = 1;
            for action in actions {
                reached.insert(action);
                match action {
                    0 => {
                        let envelope =
                            test_support::answer(&f.public, &challenge.challenge, "one-use")
                                .expect("seal")
                                .expect("envelope");
                        let _ = f
                            .account
                            .submit(f.target(), SubmitMachineOnboardingEnvelope { envelope })
                            .await;
                    }
                    1 => {
                        let _ = f
                            .account
                            .cancel(
                                f.target(),
                                CancelMachineOnboarding {
                                    ceremony_id: challenge.ceremony_id.clone(),
                                },
                            )
                            .await;
                    }
                    2 => {
                        serial += 1;
                        let request = f.begin(serial);
                        if matches!(
                            f.account.begin(f.target(), request).await,
                            Ok(BeginMachineOnboardingReply::Accepted {})
                        ) {
                            // An accepted sign-in tells its challenge or its end.
                            let ceremony = f.begin(serial).ceremony_id;
                            while !f.settlements.contains(&ceremony) {
                                f.call_waiting().await;
                                if let Some(next) = f.pump() {
                                    challenge = next;
                                    break;
                                }
                            }
                        }
                    }
                    3 => f.clock.advance(Duration::from_secs(11)).expect("deadline"),
                    4 => {
                        f.controls.failed.store(true, Ordering::SeqCst);
                        f.controls.release.notify_one();
                    }
                    _ => {
                        f.account.registration(None);
                        tokio::task::yield_now().await;
                        f.account.registration(Some(f.registration.clone()));
                    }
                }
                // Only mixes the order of the steps; nothing is waited for here.
                for _ in 0..8 {
                    f.pump();
                    tokio::task::yield_now().await;
                }
            }
            f.stop().await;
        });
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    assert_eq!(reached.len(), 6);
}

use restore::write_token;
#[path = "ceremony_restore_test.rs"]
mod restore;

#[tokio::test]
async fn verified_result_waits_an_hour_for_save_and_still_settles() {
    let mut f = Fixture::new().await;
    let challenge = f.start(913).await;
    let envelope = test_support::answer(&f.public, &challenge.challenge, "one-use")
        .expect("answer")
        .expect("sealed");
    f.controls.hold_save.store(true, Ordering::SeqCst);
    assert!(matches!(
        f.account
            .submit(f.target(), SubmitMachineOnboardingEnvelope { envelope })
            .await,
        Ok(SubmitMachineOnboardingEnvelopeReply::Accepted {})
    ));
    f.controls.release.notify_one();
    f.controls.saving.notified().await;
    f.advance(3600);
    tokio::task::yield_now().await;
    assert!(f.settlements.is_empty());
    assert_eq!(f.controls.marked.lock().unwrap().len(), 1);
    f.controls.release_save.notify_one();
    f.drive_until(|f| f.settlements.len() == 1).await;
    let saved = f
        .account
        .0
        .accounts
        .store()
        .list_profiles(AccountHarnessKind::Claude)
        .await
        .expect("saved");
    assert_eq!(saved.len(), 1);
    assert!(f.controls.marked.lock().unwrap().is_empty());
    assert!(
        saved
            .first()
            .expect("profile")
            .local_principal_digest
            .is_some()
    );
    f.stop().await;
}

#[tokio::test]
async fn submitted_code_keeps_verifying_past_expiry_and_reconnect_delivers_the_saved_result() {
    let mut f = Fixture::new().await;
    let mut begin = f.begin(915);
    begin.expires_at_ms = crate::wire_mapping::time(f.account.0.now() + 900_000).unwrap();
    let challenge = f.start_request(begin).await;
    let envelope = test_support::answer(&f.public, &challenge.challenge, "one-use")
        .unwrap()
        .unwrap();
    f.advance(899);
    assert!(matches!(
        f.account
            .submit(f.target(), SubmitMachineOnboardingEnvelope { envelope })
            .await,
        Ok(SubmitMachineOnboardingEnvelopeReply::Accepted {})
    ));
    f.controls.sealed.notified().await;
    f.advance(3600);
    tokio::task::yield_now().await;
    assert!(f.settlements.is_empty());
    f.disconnect().await;
    f.controls.release.notify_one();
    while f
        .account
        .0
        .accounts
        .store()
        .list_profiles(AccountHarnessKind::Claude)
        .await
        .unwrap()
        .is_empty()
    {
        tokio::task::yield_now().await;
    }
    assert!(f.settlements.is_empty());
    f.reconnect(false).await;
    f.drive_until(|f| f.settlements.len() == 1).await;
    assert!(f.settlements.contains(&challenge.ceremony_id));
    f.stop().await;
}

#[tokio::test]
async fn device_code_waits_for_openai_after_the_mac_deadline() {
    let mut f = Fixture::new().await;
    let mut request = f.begin(917);
    request.harness = HarnessAccountKindWire::Codex;
    request.method = OnboardingMethodWire::DeviceCode;
    request.expires_at_ms = crate::wire_mapping::time(f.account.0.now() + 900_000).unwrap();
    let challenge = f.start_request(request).await;
    f.controls.sealed.notified().await;
    f.advance(899);
    f.advance(31);
    f.controls.release.notify_one();
    f.drive_until(|f| f.settlements.contains(&challenge.ceremony_id))
        .await;
    assert_eq!(
        f.account
            .0
            .accounts
            .store()
            .list_profiles(AccountHarnessKind::Codex)
            .await
            .unwrap()
            .len(),
        1
    );
    f.stop().await;
}
