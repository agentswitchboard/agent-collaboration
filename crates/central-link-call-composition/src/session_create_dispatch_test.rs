//! Proves Central cryptographically binds remote-create `Created` replies to the
//! exact session committed under the single-use `CentralGrant` (H3).

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use central_link_protocol::{
    CentralCall, CentralCallReply, CentralLinkRpc, MacCallAddress, MacCallDeliveryKey,
    TypedCallResult,
    approval_rpc::ApprovalHolderTarget,
    session_create_rpc::{
        CreateRemoteSessionRefusal, CreateRemoteSessionRequest, CreateSessionTarget,
        ExecuteCreateSession, ExecuteCreateSessionReply, RemoteCreateCreator,
        RemoteProviderEndpoint, RemoteSessionAccess,
    },
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    CentralLinkDispatcher, LinkCallCompletion, OwnerCreateAuthority, PersonCreateSessionOutcome,
    RemoteCreateExecuteFuture, RemoteCreateLookupFuture, RemoteCreateMacTransport,
    TypedCallCarrier, ValidatedMachineConnection,
};
use fleet_approvals::CommittedApprovalNotice;
use fleet_identity_protocol::{
    EnrollmentId, HarnessKind, OrganizationId, RegisterFleetSession, RegisterFleetSessionReply,
    RegisterMode, SessionCreator, SessionKind,
};
use fleet_rpc::{CallFailure, Envelope};
use workspace_ids::{
    ApprovalRequestId, CentralSessionId, MachineId, SessionId, SessionRef, WorkspaceId,
};

use crate::{
    ApprovalAlarmPublication, ApprovalDeliveryTransport, ApprovalTransactionFailure,
    ApprovalTransactionFuture, CommittedApprovalApply, OrganizationApprovalTransactions,
    OrganizationLinkDispatcher, OrganizationSessionTransactions, SessionApplyFailure,
    SessionApplyFuture, SessionApplyResult, SessionApplySuccess, SessionEntropyUnavailable,
    approval_delivery::{ApprovalMacCall, SelectedApprovalSocket},
    composition_test_store::{
        ATTACHMENT_EXPIRES_MS, CompositionStore, CountingIds, FixedClock, OWNER, TestLoan,
        organization,
    },
};

const WORKSPACE_ID: &str = "019ac19f-aa00-7000-8000-00000000a1f0";

#[derive(Clone)]
struct StoreTx {
    store: Arc<CompositionStore>,
    answer_lost: Arc<AtomicBool>,
}

impl StoreTx {
    fn new(store: Arc<CompositionStore>) -> Self {
        Self {
            store,
            answer_lost: Arc::default(),
        }
    }
}

impl OrganizationSessionTransactions for StoreTx {
    type Transaction<'connection> = TestLoan;

    fn apply(
        &self,
        _admitted_organization: OrganizationId,
        dispatch: impl for<'loan, 'connection> FnOnce(
            &'loan mut Self::Transaction<'connection>,
        ) -> SessionApplyFuture<'loan>
        + Send
        + 'static,
    ) -> impl Future<Output = SessionApplyResult> + Send {
        let store = Arc::clone(&self.store);
        let answer_lost = Arc::clone(&self.answer_lost);
        async move {
            let mut loan = store.loan().await;
            let result = dispatch(&mut loan).await;
            if answer_lost.swap(false, Ordering::SeqCst) {
                // Drop the uncommitted loan only after a successful registration
                // has staged its grant. The dispatcher cannot know the outcome.
                assert!(matches!(&result, Ok(SessionApplySuccess::Answered(reply))
                    if matches!(reply.as_ref(), CentralCallReply::RegisterFleetSession(envelope)
                        if matches!(envelope.body, RegisterFleetSessionReply::Registered { .. }))));
                return Err(SessionApplyFailure::Store(StoreFailure::AnswerLost));
            }
            if result.is_ok() {
                loan.commit().await;
            }
            result
        }
    }
}

impl OrganizationApprovalTransactions for StoreTx {
    type Transaction<'connection> = TestLoan;

    fn apply_approval<Output: Send + 'static>(
        &self,
        _organization: OrganizationId,
        _alarm: ApprovalAlarmPublication,
        apply: impl for<'loan, 'connection> FnOnce(
            &'loan mut Self::Transaction<'connection>,
        ) -> ApprovalTransactionFuture<'loan, Output>
        + Send
        + 'static,
    ) -> impl Future<Output = Result<CommittedApprovalApply<Output>, ApprovalTransactionFailure>> + Send
    {
        let store = Arc::clone(&self.store);
        async move {
            let mut loan = store.loan().await;
            let output = apply(&mut loan)
                .await
                .map_err(ApprovalTransactionFailure::RolledBack)?;
            loan.commit().await;
            Ok(CommittedApprovalApply {
                output,
                publication_failure: None,
            })
        }
    }
}

struct DummyApprovalTransport;

impl ApprovalDeliveryTransport for DummyApprovalTransport {
    fn rounds_for(
        &self,
        _: &MacCallAddress,
        _: Option<&MacCallDeliveryKey>,
    ) -> Option<Arc<crate::SocketApprovalRounds>> {
        None
    }
    fn wait_for_retry(&self) -> LinkCallCompletion {
        panic!("offline fixture cannot retry")
    }
    fn offer_notice(
        &self,
        _notice: CommittedApprovalNotice,
        _: crate::ApprovalTry,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<ApprovalMacCall<crate::NoticeAnswer>, CallFailure>>
                + Send
                + 'static,
        >,
    > {
        Box::pin(async { Err(CallFailure::NeverReached) })
    }

    fn select(
        &self,
        _target: ApprovalHolderTarget,
        _request_id: ApprovalRequestId,
        _: crate::ApprovalTry,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<ApprovalMacCall<SelectedApprovalSocket>, CallFailure>>
                + Send
                + 'static,
        >,
    > {
        Box::pin(async { Err(CallFailure::NeverReached) })
    }

    fn reclaim_mac_call(
        &self,
        _address: MacCallAddress,
        _item: MacCallDeliveryKey,
    ) -> LinkCallCompletion {
        Box::pin(async {})
    }
}

fn fill_secret(bytes: &mut [u8; 32]) -> Result<(), SessionEntropyUnavailable> {
    static NEXT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);
    let seed = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    bytes.fill(seed);
    Ok(())
}

type ScriptedCreateFn = Box<
    dyn Fn(CreateSessionTarget, ExecuteCreateSession) -> RemoteCreateExecuteFuture<'static>
        + Send
        + Sync,
>;

struct ScriptedRemoteCreateTransport {
    enrollment: EnrollmentId,
    on_execute: Mutex<Option<ScriptedCreateFn>>,
}

impl RemoteCreateMacTransport for ScriptedRemoteCreateTransport {
    fn target_enrollment_for_create<'call>(
        &'call self,
        _organization_id: &'call OrganizationId,
        _target_machine_id: &'call MachineId,
    ) -> RemoteCreateLookupFuture<'call> {
        let enrollment = self.enrollment.clone();
        Box::pin(async move { Ok(enrollment) })
    }

    fn execute_create_session<'call>(
        &'call self,
        target: CreateSessionTarget,
        request: ExecuteCreateSession,
    ) -> RemoteCreateExecuteFuture<'call> {
        let callback = self
            .on_execute
            .lock()
            .unwrap()
            .take()
            .expect("scripted execute callback");
        callback(target, request)
    }
}

fn fixture_provider_endpoint() -> RemoteProviderEndpoint {
    RemoteProviderEndpoint {
        service_id: "019a0000-0000-7000-8000-00000000b101".to_owned(),
        endpoint_id: "claude-local".to_owned(),
    }
}

fn owner_create_request(op_id: &str, target_machine_id: MachineId) -> CreateRemoteSessionRequest {
    CreateRemoteSessionRequest {
        operation_id: op_id.to_owned(),
        target_machine_id,
        workspace_id: Some(WORKSPACE_ID.parse::<WorkspaceId>().unwrap()),
        agent_program: HarnessKind::Claude,
        working_directory: "/tmp/remote-create-test".to_owned(),
        access: RemoteSessionAccess::WorkspaceWrite,
        mode: "acceptEdits".to_owned(),
        model: None,
        effort: None,
        fast: None,
        work_roots: Vec::new(),
        caller_session: None,
        delegate: false,
    }
}

async fn register_via_grant(
    dispatcher: &OrganizationLinkDispatcher<StoreTx, StoreTx>,
    machine: &ValidatedMachineConnection,
    agent_session_id: &str,
    execute: &ExecuteCreateSession,
) -> (CentralSessionId, SessionRef) {
    let reply = registration_reply(dispatcher, machine, agent_session_id, execute).await;
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        ..
    } = reply
    else {
        panic!("expected Registered reply, got {reply:?}");
    };
    (central_session_id, address)
}

fn registration_call(agent_session_id: &str, execute: &ExecuteCreateSession) -> CentralCall {
    RegisterFleetSessionRpc::request(Envelope {
        target: organization(),
        body: RegisterFleetSession {
            agent_session_id: agent_session_id.parse().unwrap(),
            workspace_id: Some(execute.workspace_id.clone()),
            agent_program: execute.agent_program.clone(),
            session_kind: SessionKind::Ordinary {},
            creator: SessionCreator::CentralGrant {
                execution: fleet_identity_protocol::SessionStartExecution::new(
                    execute.operation_id.clone(),
                    execute.mode.clone(),
                    execute.access,
                )
                .unwrap(),
                grant: execute.grant.clone(),
            },
            mode: RegisterMode::Initial {},
            title: None,
        },
    })
}

/// The target's `RegisterFleetSession` answer for the grant `execute` carries.
async fn registration_reply(
    dispatcher: &OrganizationLinkDispatcher<StoreTx, StoreTx>,
    machine: &ValidatedMachineConnection,
    agent_session_id: &str,
    execute: &ExecuteCreateSession,
) -> RegisterFleetSessionReply {
    let call = registration_call(agent_session_id, execute);
    let work = dispatcher
        .dispatch(machine, call, TypedCallCarrier::Session)
        .await
        .expect("register dispatch ok");
    let Ok(TypedCallResult::Answered {
        reply: CentralCallReply::RegisterFleetSession(reply),
    }) = work.result
    else {
        panic!("expected RegisterFleetSession reply, got {:?}", work.result);
    };
    reply.body
}

#[tokio::test]
async fn central_refuses_unconsumed_or_mismatched_remote_create_reply_and_accepts_exact_commit() {
    let store = Arc::new(CompositionStore::open().await);
    let machine = store.machine().await;
    // Seed active workspace + machine allowance via one fixture session.
    let (prior_central_id, _) = store
        .register_session(&machine, "prior-session", 1, 1_000)
        .await;
    store.seed_owner_member().await;

    let transport = Arc::new(ScriptedRemoteCreateTransport {
        enrollment: machine.enrollment_id().clone(),
        on_execute: Mutex::new(None),
    });
    let dispatcher = Arc::new(
        OrganizationLinkDispatcher::new(
            StoreTx::new(Arc::clone(&store)),
            StoreTx::new(Arc::clone(&store)),
            Arc::new(DummyApprovalTransport),
            Arc::new(FixedClock(2_000)),
            Arc::new(CountingIds::default()),
            fill_secret,
        )
        .with_remote_create_transport(Arc::clone(&transport) as Arc<dyn RemoteCreateMacTransport>),
    );

    // Case 1: Target Mac returns Created pointing at an older session WITHOUT consuming the grant.
    let target_machine = machine.machine_id().clone();
    let prior_id_for_cb = prior_central_id.clone();
    *transport.on_execute.lock().unwrap() = Some(Box::new(move |target, _req| {
        let prior_id = prior_id_for_cb.clone();
        Box::pin(async move {
            Ok(ExecuteCreateSessionReply::Created {
                session: SessionRef {
                    machine_id: target.machine_id,
                    session_id: "prior-session".parse().unwrap(),
                },
                central_session_id: prior_id,
                provider_endpoint: fixture_provider_endpoint(),
            })
        })
    }));
    let unconsumed = dispatcher
        .dispatch_person_create_session(
            &organization(),
            owner(),
            owner_create_request(
                "019a0000-0000-7000-8000-000000005001",
                target_machine.clone(),
            ),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            unconsumed,
            PersonCreateSessionOutcome::Refused(CreateRemoteSessionRefusal::ExecutionFailed { .. })
        ),
        "unconsumed grant returning prior session must be hard refused: {unconsumed:?}"
    );

    // Case 2: Grant IS consumed & committed, but reply spoofs a different central_session_id.
    let disp_for_cb = Arc::clone(&dispatcher);
    let mac_for_cb = machine.clone();
    let bogus_central_id: CentralSessionId =
        "019a0000-0000-7000-8000-000000009999".parse().unwrap();
    *transport.on_execute.lock().unwrap() = Some(Box::new(move |_target, req| {
        let disp = Arc::clone(&disp_for_cb);
        let mac = mac_for_cb.clone();
        let bogus_id = bogus_central_id.clone();
        Box::pin(async move {
            let (_real_central_id, address) =
                register_via_grant(&disp, &mac, "committed-mismatch-cid", &req).await;
            Ok(ExecuteCreateSessionReply::Created {
                session: address,
                central_session_id: bogus_id,
                provider_endpoint: fixture_provider_endpoint(),
            })
        })
    }));
    let wrong_cid = dispatcher
        .dispatch_person_create_session(
            &organization(),
            owner(),
            owner_create_request(
                "019a0000-0000-7000-8000-000000005002",
                target_machine.clone(),
            ),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            wrong_cid,
            PersonCreateSessionOutcome::Refused(CreateRemoteSessionRefusal::ExecutionFailed { .. })
        ),
        "mismatched central_session_id must be hard refused: {wrong_cid:?}"
    );

    // Case 3: Grant IS consumed & committed, but reply spoofs a different agent session_id.
    let disp_for_cb = Arc::clone(&dispatcher);
    let mac_for_cb = machine.clone();
    *transport.on_execute.lock().unwrap() = Some(Box::new(move |target, req| {
        let disp = Arc::clone(&disp_for_cb);
        let mac = mac_for_cb.clone();
        Box::pin(async move {
            let (real_central_id, _address) =
                register_via_grant(&disp, &mac, "committed-mismatch-sid", &req).await;
            Ok(ExecuteCreateSessionReply::Created {
                session: SessionRef {
                    machine_id: target.machine_id,
                    session_id: "spoofed-agent-id".parse::<SessionId>().unwrap(),
                },
                central_session_id: real_central_id,
                provider_endpoint: fixture_provider_endpoint(),
            })
        })
    }));
    let wrong_sid = dispatcher
        .dispatch_person_create_session(
            &organization(),
            owner(),
            owner_create_request(
                "019a0000-0000-7000-8000-000000005003",
                target_machine.clone(),
            ),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            wrong_sid,
            PersonCreateSessionOutcome::Refused(CreateRemoteSessionRefusal::ExecutionFailed { .. })
        ),
        "mismatched agent session_id must be hard refused: {wrong_sid:?}"
    );

    // Case 4: Grant IS consumed & committed AND reply matches exact committed identity -> Created!
    let disp_for_cb = Arc::clone(&dispatcher);
    let mac_for_cb = machine.clone();
    *transport.on_execute.lock().unwrap() = Some(Box::new(move |_target, req| {
        let disp = Arc::clone(&disp_for_cb);
        let mac = mac_for_cb.clone();
        // DA-R5: the target is told who the verified Person is.
        assert_eq!(
            req.creator,
            RemoteCreateCreator::Person {
                person_id: OWNER.parse().unwrap()
            }
        );
        Box::pin(async move {
            let (real_central_id, address) =
                register_via_grant(&disp, &mac, "committed-exact-ok", &req).await;
            Ok(ExecuteCreateSessionReply::Created {
                session: address,
                central_session_id: real_central_id,
                provider_endpoint: fixture_provider_endpoint(),
            })
        })
    }));
    let exact = dispatcher
        .dispatch_person_create_session(
            &organization(),
            owner(),
            owner_create_request(
                "019a0000-0000-7000-8000-000000005004",
                target_machine.clone(),
            ),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            exact,
            PersonCreateSessionOutcome::Created(ref created)
                if created.target.session_id.as_str() == "committed-exact-ok"
                    && created.membership_generation.get() == 1
        ),
        "exact committed grant settlement must succeed: {exact:?}"
    );

    // Case 4b (DEL-04 V3): with the grant at the machine and the Owner's membership
    // unchanged (same generation), Sign-in raises the Owner's person floor. The
    // registration re-reads the floors under the held grant and refuses, writing nothing.
    let disp_for_cb = Arc::clone(&dispatcher);
    let mac_for_cb = machine.clone();
    let store_for_cb = Arc::clone(&store);
    let refused_registration = Arc::new(Mutex::new(None));
    let refused_slot = Arc::clone(&refused_registration);
    *transport.on_execute.lock().unwrap() = Some(Box::new(move |_target, req| {
        let disp = Arc::clone(&disp_for_cb);
        let mac = mac_for_cb.clone();
        let store = Arc::clone(&store_for_cb);
        let slot = Arc::clone(&refused_slot);
        Box::pin(async move {
            store
                .execute(
                    "UPDATE signin_person_authorization_floors \
                     SET minimum_revision = minimum_revision + 1",
                )
                .await;
            let reply = registration_reply(&disp, &mac, "floor-raised", &req).await;
            *slot.lock().unwrap() = Some(reply);
            Ok(ExecuteCreateSessionReply::Refused {
                reason: CreateRemoteSessionRefusal::execution_failed("registration refused"),
            })
        })
    }));
    let floor_raised = dispatcher
        .dispatch_person_create_session(
            &organization(),
            owner(),
            owner_create_request(
                "019a0000-0000-7000-8000-000000005006",
                target_machine.clone(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        refused_registration.lock().unwrap().take(),
        Some(RegisterFleetSessionReply::Refused {
            reason: fleet_identity_protocol::RegisterSessionRefusal::CreatorNotAllowed {},
        }),
        "a raised floor at an unchanged membership must refuse the registration"
    );
    assert!(
        matches!(floor_raised, PersonCreateSessionOutcome::Refused(_)),
        "{floor_raised:?}"
    );
    store
        .execute(
            "UPDATE signin_person_authorization_floors \
             SET minimum_revision = minimum_revision - 1",
        )
        .await;

    // Case 5: an Owner who is no longer an active member is refused before any machine is
    // asked (no execute callback is armed, so reaching the machine would panic).
    store
        .execute("UPDATE workspace_members SET state = 'removed', removed_at = '1970-01-01T00:00:01.000Z', removed_by_person_id = person_id")
        .await;
    let unjoined = dispatcher
        .dispatch_person_create_session(
            &organization(),
            owner(),
            owner_create_request("019a0000-0000-7000-8000-000000005005", target_machine),
        )
        .await
        .unwrap();
    assert_eq!(unjoined, PersonCreateSessionOutcome::NotPermitted);
}

fn owner() -> OwnerCreateAuthority {
    OwnerCreateAuthority {
        person_id: OWNER.parse().unwrap(),
        organization_revision: 3,
        person_revision: 4,
        valid_until_ms: fleet_identity_protocol::UnixMillis::try_from(ATTACHMENT_EXPIRES_MS)
            .unwrap(),
    }
}

#[tokio::test]
async fn d136_reenrollment_between_owner_check_and_lookup_never_dispatches() {
    let store = Arc::new(CompositionStore::open().await);
    let machine = store.machine().await;
    store
        .register_session(&machine, "prior-session", 1, 1_000)
        .await;
    store.seed_owner_member().await;
    let other = EnrollmentId::try_from("019a0000-0000-7000-8000-000000005222".to_owned()).unwrap();
    assert_ne!(machine.enrollment_id(), &other);
    let dispatcher = OrganizationLinkDispatcher::new(
        StoreTx::new(Arc::clone(&store)),
        StoreTx::new(store),
        Arc::new(DummyApprovalTransport),
        Arc::new(FixedClock(2_000)),
        Arc::new(CountingIds::default()),
        fill_secret,
    )
    .with_remote_create_transport(Arc::new(ScriptedRemoteCreateTransport {
        enrollment: other,
        // Any attempted execution fails the test in the transport.
        on_execute: Mutex::new(None),
    }));
    let outcome = dispatcher
        .dispatch_person_create_session(
            &organization(),
            owner(),
            owner_create_request(
                "019a0000-0000-7000-8000-000000005221",
                machine.machine_id().clone(),
            ),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            outcome,
            PersonCreateSessionOutcome::Refused(CreateRemoteSessionRefusal::MachineOffline {})
        ),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn answer_lost_on_grant_registration_keeps_grant_fenced_against_second_claimant() {
    let store = Arc::new(CompositionStore::open().await);
    let machine = store.machine().await;
    store
        .register_session(&machine, "prior-session", 1, 1_000)
        .await;
    store.seed_owner_member().await;
    let transactions = StoreTx::new(store.clone());
    let answer_lost = transactions.answer_lost.clone();
    let transport = Arc::new(ScriptedRemoteCreateTransport {
        enrollment: machine.enrollment_id().clone(),
        on_execute: Mutex::new(None),
    });
    let dispatcher = Arc::new(
        OrganizationLinkDispatcher::new(
            transactions.clone(),
            transactions,
            Arc::new(DummyApprovalTransport),
            Arc::new(FixedClock(2_000)),
            Arc::new(CountingIds::default()),
            fill_secret,
        )
        .with_remote_create_transport(transport.clone()),
    );
    let target = machine.machine_id().clone();
    let registration = dispatcher.clone();
    // Both attempts run inside the same CallMac, before the issuer drops its guard.
    *transport.on_execute.lock().unwrap() = Some(Box::new(move |_, execute| {
        let dispatcher = registration.clone();
        let machine = machine.clone();
        let answer_lost = answer_lost.clone();
        Box::pin(async move {
            answer_lost.store(true, Ordering::SeqCst);
            let first = dispatcher
                .dispatch(
                    &machine,
                    registration_call("lost-answer", &execute),
                    TypedCallCarrier::Session,
                )
                .await;
            assert!(matches!(first, Err(StoreFailure::AnswerLost)));
            assert!(!answer_lost.load(Ordering::SeqCst));

            let second =
                registration_reply(&dispatcher, &machine, "second-claimant", &execute).await;
            assert_eq!(second, RegisterFleetSessionReply::WrongSecret {});
            Ok(ExecuteCreateSessionReply::Refused {
                reason: CreateRemoteSessionRefusal::execution_failed("registration answer lost"),
            })
        })
    }));
    let outcome = dispatcher
        .dispatch_person_create_session(
            &organization(),
            owner(),
            owner_create_request("019a0000-0000-7000-8000-000000005223", target),
        )
        .await
        .unwrap();
    assert_eq!(
        outcome,
        PersonCreateSessionOutcome::Refused(CreateRemoteSessionRefusal::execution_failed(
            "registration answer lost"
        ))
    );
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM actor_machine_sessions")
            .await,
        1
    );
}
