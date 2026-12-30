use super::{
    AdapterOperationFailure, Arc, CancellationToken, ConversationCreateOutcome,
    ConversationOperationFailureKind, ConversationOperationFailureStage, EndpointRef, HashSet,
    ManagedCodexBearerPort, ManagedCodexFailure, ManagedCodexLaunchPort,
    ManagedCodexSessionLifecycle, Mutex, OnceLock, OperationId, PanicCleanupHandle,
    ProviderOperationEffect, ProviderOperationStage, ProviderReconciliationState, SessionRef,
};
use crate::registration_fixture::{
    CHILD_ID, RegistrationFixture, create_request, parent, session_ref,
};
use central_link_protocol::{CentralCall, CentralCallReply};
use collaboration_protocol::{
    CodexGeneration, ConversationBindingIdentity, OperationEffect, OperationFailureKind,
    ProviderOperationKind,
};
use fleet_identity_protocol::{RegisterFleetSessionReply, SessionSecret, SessionStartEligibility};
use fleet_rpc::Envelope;
use std::{cell::Cell, time::Duration};
use switchboard_session_store_contracts::{
    ProviderOperationAdmission, ProviderOperationAdmissionResult,
};
use tokio_util::task::TaskTracker;

const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Bearers {
    minted: Mutex<Vec<OperationId>>,
    bound: Mutex<Vec<SessionRef>>,
    revoked: Mutex<Vec<SessionRef>>,
}

impl ManagedCodexBearerPort for Bearers {
    type Pending = ();
    fn mint_pending(
        &self,
        _: EndpointRef,
        operation: OperationId,
    ) -> std::io::Result<((), zeroize::Zeroizing<String>)> {
        self.minted
            .lock()
            .map_err(|_| std::io::Error::other("mint log poisoned"))?
            .push(operation);
        Ok(((), zeroize::Zeroizing::new("pending".to_owned())))
    }
    fn settle_for_activation(&self, (): (), target: &SessionRef) -> bool {
        self.bound.lock().unwrap().push(target.clone());
        true
    }
    fn ensure_bound_if_missing(
        &self,
        _: &SessionRef,
    ) -> std::io::Result<Option<zeroize::Zeroizing<String>>> {
        Err(std::io::Error::other("unexpected resume"))
    }
    fn revoke_session(&self, target: &SessionRef) {
        self.revoked.lock().unwrap().push(target.clone());
    }
}

fn child() -> SessionRef {
    let mut target = session_ref(CHILD_ID);
    target.endpoint.endpoint_id = "codex-local".to_owned().try_into().unwrap();
    target
}

fn refusal() -> Box<AdapterOperationFailure> {
    Box::new(AdapterOperationFailure {
        kind: OperationFailureKind::Unavailable,
        service_kind: None,
        stage: "initialize".into(),
        effect: OperationEffect::None,
        message: "adapter unavailable".into(),
        code: None,
        data: None,
    })
}

enum LaunchResult {
    Fail,
    FailActivation,
    Panic { dispatched: bool },
}

struct Launch {
    lifecycle: Arc<ManagedCodexSessionLifecycle<Bearers>>,
    operation: OperationId,
    result: LaunchResult,
    entered: CancellationToken,
    release: CancellationToken,
    launches: Arc<Mutex<Vec<OperationId>>>,
    cleanup: Arc<Mutex<Vec<OperationId>>>,
}

impl Launch {
    async fn admit(&self, dispatched: bool) {
        let registrar = self.lifecycle.registration.get().unwrap();
        let mut store = registrar.store.lock().await;
        let admitted = store
            .admit(ProviderOperationAdmission {
                operation_id: self.operation.clone(),
                operation_kind: ProviderOperationKind::ConversationCreate,
                binding: ConversationBindingIdentity::CodexAcp {
                    endpoint: child().endpoint,
                    listener_path: "/fixture/acp.sock".to_owned().try_into().unwrap(),
                    generation: CodexGeneration {
                        service_epoch: CHILD_ID.to_owned().try_into().unwrap(),
                        generation: 1_u64.try_into().unwrap(),
                    },
                },
                admitted_at_ms: registrar.now_ms(),
            })
            .await
            .unwrap();
        assert!(matches!(
            admitted,
            ProviderOperationAdmissionResult::Admitted(_)
        ));
        if dispatched {
            store
                .mark_may_have_dispatched(&self.operation, registrar.now_ms())
                .await
                .unwrap();
        }
    }
}

impl ManagedCodexLaunchPort for Launch {
    type Binding = ();

    fn panic_cleanup_handle(&self) -> Option<PanicCleanupHandle> {
        let cleanup = self.cleanup.clone();
        Some(Arc::new(move |id| {
            cleanup.lock().unwrap().push(id);
            Box::pin(async {})
        }))
    }

    async fn launch(
        &mut self,
        _: zeroize::Zeroizing<String>,
    ) -> Result<(SessionRef, ()), Box<AdapterOperationFailure>> {
        self.launches.lock().unwrap().push(self.operation.clone());
        if let LaunchResult::Panic { dispatched } = self.result {
            self.admit(dispatched).await;
        }
        self.entered.cancel();
        self.release.cancelled().await;
        match self.result {
            LaunchResult::Fail => Err(refusal()),
            LaunchResult::FailActivation => Ok((child(), ())),
            LaunchResult::Panic { .. } => panic!("injected launch panic"),
        }
    }

    async fn discard(self) {
        panic!("unexpected discard")
    }
    async fn activate(
        self,
        (): (),
    ) -> Result<ConversationCreateOutcome, Box<AdapterOperationFailure>> {
        Err(refusal())
    }
}

type Outcome = Result<ConversationCreateOutcome, ManagedCodexFailure>;

struct Harness {
    fixture: RegistrationFixture,
    lifecycle: Arc<ManagedCodexSessionLifecycle<Bearers>>,
    tracker: TaskTracker,
    launches: Arc<Mutex<Vec<OperationId>>>,
    cleanup: Arc<Mutex<Vec<OperationId>>>,
    eligibility: Cell<usize>,
}

impl Harness {
    async fn new() -> Self {
        let fixture = RegistrationFixture::new().await;
        let registrar = fixture.open_registrar().await;
        fixture.record_registered_parent(&registrar).await;
        fixture
            .save_parent_credential(&registrar, None, "claude-local", false)
            .await;
        let lifecycle = Arc::new(ManagedCodexSessionLifecycle::new(
            Arc::new(OnceLock::from(registrar)),
            Bearers::default(),
            CancellationToken::new(),
        ));
        Self {
            fixture,
            lifecycle,
            tracker: TaskTracker::new(),
            launches: Arc::default(),
            cleanup: Arc::default(),
            eligibility: Cell::new(0),
        }
    }

    fn launch(&self, result: LaunchResult) -> Launch {
        Launch {
            lifecycle: self.lifecycle.clone(),
            operation: create_request().operation_id,
            result,
            entered: CancellationToken::new(),
            release: CancellationToken::new(),
            launches: self.launches.clone(),
            cleanup: self.cleanup.clone(),
        }
    }

    fn create(&self, launch: Launch) -> impl Future<Output = Outcome> + Send + 'static {
        let lifecycle = self.lifecycle.clone();
        let tracker = self.tracker.clone();
        let clock = self.fixture.clock.clone();
        let mut request = create_request();
        request.created_by = parent().into();
        request.approver = parent().into();
        request.operation_id = launch.operation.clone();
        request.endpoint = child().endpoint;
        request.settings = Some(Default::default());
        async move {
            lifecycle
                .create_tracked(
                    request,
                    Some((parent(), None)),
                    launch,
                    &tracker,
                    clock.as_ref(),
                    TIMEOUT,
                )
                .await
        }
    }

    async fn drive<T>(&self, action: impl Future<Output = T>) -> T {
        // The call lane and the supervised launch run on separate tasks.
        self.fixture
            .drive(
                async {
                    tokio::pin!(action);
                    loop {
                        tokio::select! {
                            biased;
                            result = &mut action => return result,
                            () = tokio::task::yield_now() => {}
                        }
                    }
                },
                |call| match call {
                    CentralCall::CheckSessionStartEligibility(call) => {
                        self.eligibility.set(self.eligibility.get() + 1);
                        CentralCallReply::CheckSessionStartEligibility(Envelope {
                            target: call.target.clone(),
                            body: SessionStartEligibility::Eligible {
                                workspace_id: self.fixture.attachment.workspace_id.clone(),
                                binding: call.body.binding().unwrap(),
                            },
                        })
                    }
                    CentralCall::RegisterFleetSession(call) => {
                        CentralCallReply::RegisterFleetSession(Envelope {
                            target: call.target.clone(),
                            body: RegisterFleetSessionReply::Registered {
                                central_session_id: CHILD_ID.parse().unwrap(),
                                address: workspace_ids::SessionRef {
                                    machine_id: self.fixture.attachment.machine_id.clone(),
                                    session_id: CHILD_ID.parse().unwrap(),
                                },
                                secret: SessionSecret::from_bytes(&[0x54; 32]),
                            },
                        })
                    }
                    _ => panic!("unexpected Central call"),
                },
            )
            .await
    }

    async fn run(&self, result: LaunchResult) -> Outcome {
        let launch = self.launch(result);
        launch.release.cancel();
        self.drive(Box::pin(self.create(launch))).await
    }

    async fn drain(&self) {
        self.tracker.close();
        self.tracker.wait().await;
        assert!(
            self.lifecycle
                .in_flight_operations
                .lock()
                .unwrap()
                .is_empty()
        );
    }

    async fn assert_terminal(&self, id: &OperationId, dispatched: bool) {
        let registrar = self.lifecycle.registration.get().unwrap();
        let row = registrar
            .store
            .lock()
            .await
            .inspect(id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.stage, ProviderOperationStage::Terminal);
        assert_eq!(row.terminal_at_ms, Some(registrar.now_ms()));
        let expected = if dispatched {
            (
                ProviderOperationEffect::Unknown,
                ProviderReconciliationState::Unresolved,
            )
        } else {
            (
                ProviderOperationEffect::None,
                ProviderReconciliationState::NotReconcilable,
            )
        };
        assert_eq!((row.effect, row.reconciliation_state), expected);
    }

    fn assert_attempts(&self, ids: &HashSet<OperationId>) {
        assert_eq!(self.eligibility.get(), ids.len());
        for attempts in [&self.launches, &self.lifecycle.bearers.minted] {
            let attempts = attempts.lock().unwrap();
            assert_eq!(attempts.len(), ids.len());
            assert_eq!(attempts.iter().cloned().collect::<HashSet<_>>(), *ids);
        }
    }
}

fn assert_admission(
    outcome: Outcome,
    operation: &OperationId,
    kind: ConversationOperationFailureKind,
) {
    let Err(ManagedCodexFailure::Admission(failure)) = outcome else {
        panic!("expected typed admission error")
    };
    assert_eq!(failure.kind, kind, "{failure:?}");
    assert_eq!(failure.operation_id.as_ref(), Some(operation));
    let expected = if kind == ConversationOperationFailureKind::InvalidRequest {
        (
            ConversationOperationFailureStage::Validation,
            ProviderOperationEffect::None,
        )
    } else {
        (
            ConversationOperationFailureStage::Settlement,
            ProviderOperationEffect::Unknown,
        )
    };
    assert_eq!((failure.stage, failure.effect), expected);
}

#[tokio::test]
async fn codex_grant_is_absent_before_registration_and_preserves_registered_policy() {
    let lifecycle = ManagedCodexSessionLifecycle::new(
        Arc::default(),
        Bearers::default(),
        CancellationToken::new(),
    );
    assert!(matches!(
        lifecycle.registered_codex_grant(&child()).await,
        Ok(None)
    ));

    let harness = Harness::new().await;
    // Activation runs after registration, so even this failed binding has a saved grant.
    assert!(matches!(
        harness.run(LaunchResult::FailActivation).await,
        Err(ManagedCodexFailure::Adapter {
            target: Some(_),
            ..
        })
    ));
    let grant = harness
        .lifecycle
        .registered_codex_grant(&child())
        .await
        .unwrap()
        .unwrap();
    let expected = create_request();
    assert_eq!(grant.access, expected.requested_policy.access);
    assert_eq!(grant.working_directory, expected.working_directory);
    assert!(grant.scratch_folder.is_none());
    harness.drain().await;
}

#[tokio::test]
async fn activate_failure_attaches_registered_target_unknown_effect_and_revokes_bearer() {
    let harness = Harness::new().await;
    let Err(ManagedCodexFailure::Adapter { failure, target }) =
        harness.run(LaunchResult::FailActivation).await
    else {
        panic!("expected activation failure")
    };
    assert_eq!(target, Some(child()));
    assert_eq!(failure.effect, OperationEffect::Unknown);
    assert_eq!(*harness.lifecycle.bearers.bound.lock().unwrap(), [child()]);
    assert_eq!(
        *harness.lifecycle.bearers.revoked.lock().unwrap(),
        [child()]
    );
}

#[tokio::test]
async fn launch_failure_before_registration_keeps_target_none() {
    let harness = Harness::new().await;
    let Err(ManagedCodexFailure::Adapter { failure, target }) =
        harness.run(LaunchResult::Fail).await
    else {
        panic!("expected launch failure")
    };
    assert!(target.is_none());
    assert_eq!(failure.effect, OperationEffect::None);
    assert!(harness.lifecycle.bearers.bound.lock().unwrap().is_empty());
}

#[tokio::test]
async fn panicked_create_before_timeout_returns_outcome_unknown_and_marks_row_terminal() {
    for dispatched in [false, true] {
        let harness = Harness::new().await;
        let id = create_request().operation_id;
        let result = harness.run(LaunchResult::Panic { dispatched }).await;
        assert_admission(
            result,
            &id,
            ConversationOperationFailureKind::OutcomeUnknown,
        );
        harness.drain().await;
        harness.assert_terminal(&id, dispatched).await;
        assert_eq!(*harness.cleanup.lock().unwrap(), [id]);
    }
}

#[tokio::test]
async fn panicked_create_after_timeout_marks_row_terminal_and_releases_in_flight_guard() {
    let harness = Harness::new().await;
    let launch = harness.launch(LaunchResult::Panic { dispatched: true });
    let id = launch.operation.clone();
    let entered = launch.entered.clone();
    let release = launch.release.clone();
    let task = tokio::spawn(harness.create(launch));
    harness.drive(entered.cancelled()).await;
    harness.fixture.clock.advance(TIMEOUT).unwrap();
    assert!(
        matches!(task.await.unwrap(),Ok(ConversationCreateOutcome::Pending {operation_id}) if operation_id==id)
    );
    release.cancel();
    harness.drain().await;
    harness.assert_terminal(&id, true).await;
    assert_eq!(
        harness.cleanup.lock().unwrap().as_slice(),
        std::slice::from_ref(&id)
    );
    assert_admission(
        harness.run(LaunchResult::Fail).await,
        &id,
        ConversationOperationFailureKind::InvalidRequest,
    );
    harness.assert_attempts(&HashSet::from([id]));
}

#[tokio::test]
async fn duplicate_in_flight_operation_id_refused_before_prepare_start_and_mint_pending() {
    let harness = Harness::new().await;
    let first = harness.launch(LaunchResult::Fail);
    let entered = first.entered.clone();
    let release = first.release.clone();
    let id = first.operation.clone();
    let task = tokio::spawn(harness.create(first));
    harness.drive(entered.cancelled()).await;
    assert_admission(
        harness.run(LaunchResult::Fail).await,
        &id,
        ConversationOperationFailureKind::InvalidRequest,
    );
    release.cancel();
    assert!(matches!(
        task.await.unwrap(),
        Err(ManagedCodexFailure::Adapter { .. })
    ));
    harness.drain().await;
    harness.assert_attempts(&HashSet::from([id]));
}

#[tokio::test]
async fn persisted_existing_operation_id_refused_before_prepare_start_and_mint_pending() {
    let harness = Harness::new().await;
    let launch = harness.launch(LaunchResult::Fail);
    launch.admit(false).await;
    assert_admission(
        harness.run(LaunchResult::Fail).await,
        &launch.operation,
        ConversationOperationFailureKind::InvalidRequest,
    );
    harness.drain().await;
    harness.assert_attempts(&HashSet::new());
}

#[test]
fn hegel_concurrent_batches_only_launch_once_per_operation() {
    use hegel::generators as gs;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reach = [0; 3];
    hegel::Hegel::new(|case: hegel::TestCase| {
        let count = case.draw(gs::integers::<usize>().min_value(1).max_value(10));
        let ids: Vec<OperationId> = (0..count)
            .map(|_| {
                let suffix = case.draw(gs::integers::<u8>().max_value(4));
                format!("019f0000-0000-7000-8000-0000000000{suffix:02}")
                    .try_into()
                    .unwrap()
            })
            .collect();
        let should_panic = case.draw(gs::booleans());
        let (duplicates, distinct) = runtime.block_on(exercise_batch(ids, should_panic));
        reach[0] += duplicates;
        reach[1] += usize::from(distinct > 1);
        reach[2] += usize::from(should_panic);
    })
    .settings(hegel::Settings::new().test_cases(48).seed(Some(0x606)))
    .run();
    println!("managed batches [duplicates, multi-id, panic]: {reach:?}");
    assert!(reach.into_iter().all(|hits| hits > 0));
}

async fn exercise_batch(ids: Vec<OperationId>, should_panic: bool) -> (usize, usize) {
    let count = ids.len();
    let unique: HashSet<_> = ids.iter().cloned().collect();
    let harness = Harness::new().await;
    let release = CancellationToken::new();
    let mut tasks = tokio::task::JoinSet::new();
    for id in ids {
        let mut launch = harness.launch(if should_panic {
            LaunchResult::Panic { dispatched: true }
        } else {
            LaunchResult::Fail
        });
        launch.operation = id.clone();
        launch.release = release.clone();
        let attempt = harness.create(launch);
        tasks.spawn(async move { (id, attempt.await) });
    }
    let mut winners = HashSet::new();
    let mut duplicates = 0;
    harness
        .drive(async {
            while !tasks.is_empty() {
                // Keep every winner parked until all contenders have been refused.
                assert!(harness.eligibility.get() <= unique.len());
                if duplicates == count - unique.len()
                    && harness.launches.lock().unwrap().len() == unique.len()
                {
                    release.cancel();
                }
                let (id, result) = tokio::select! {
                    item = tasks.join_next() => item.unwrap().unwrap(),
                    () = tokio::task::yield_now() => continue,
                };
                if matches!(&result, Err(ManagedCodexFailure::Admission(error))
                if error.kind == ConversationOperationFailureKind::InvalidRequest)
                {
                    assert_admission(
                        result,
                        &id,
                        ConversationOperationFailureKind::InvalidRequest,
                    );
                    duplicates += 1;
                    continue;
                }
                if should_panic {
                    assert_admission(
                        result,
                        &id,
                        ConversationOperationFailureKind::OutcomeUnknown,
                    );
                } else {
                    assert!(matches!(
                        result,
                        Err(ManagedCodexFailure::Adapter { target: None, .. })
                    ));
                }
                assert!(winners.insert(id));
            }
        })
        .await;
    harness.drain().await;
    assert_eq!(winners, unique);
    assert_eq!(duplicates, count - unique.len());
    harness.assert_attempts(&unique);
    (duplicates, unique.len())
}
