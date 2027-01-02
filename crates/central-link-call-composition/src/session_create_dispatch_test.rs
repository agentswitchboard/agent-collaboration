//! Proves Central cryptographically binds remote-create `Created` replies to the
//! exact session committed under the single-use `CentralGrant` (H3).

use crate::{
    OrganizationLinkDispatcher,
    composition_test_store::{
        ATTACHMENT_EXPIRES_MS, CompositionStore, CountingIds, FixedClock, OWNER, organization,
    },
};
use central_link_protocol::{
    CentralCall, CentralCallReply, CentralLinkRpc, TypedCallResult,
    session_create_rpc::{
        CreateRemoteSessionRefusal, CreateRemoteSessionRequest, ExecuteCreateSession,
        ExecuteCreateSessionReply, RemoteCreateCreator, RemoteSessionAccess,
    },
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    CentralLinkDispatcher, OwnerCreateAuthority, PersonCreateSessionOutcome,
    RemoteCreateMacTransport, TypedCallCarrier, ValidatedMachineConnection,
};
use fleet_identity_protocol::{
    EnrollmentId, HarnessKind, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode,
    SessionCreator, SessionKind,
};
use fleet_rpc::Envelope;
use std::sync::{Arc, Mutex, atomic::Ordering};
use workspace_ids::{CentralSessionId, MachineId, SessionId, SessionRef, WorkspaceId};

const WORKSPACE_ID: &str = "019ac19f-aa00-7000-8000-00000000a1f0";

#[tokio::test]
async fn machine_dispatch_refuses_person_only_approval_lease_grant() {
    use approval_request_protocol::{
        ApprovalLeaseDurationPreset, ApprovalLeaseTarget, GrantApprovalLeaseRequest,
    };
    use central_link_protocol::{
        LinkCallRefusal, MacVocabulary, person_link_rpc::GrantApprovalLeaseRpc,
    };

    let store = Arc::new(CompositionStore::open().await);
    let machine = store.machine().await;
    let dispatcher = OrganizationLinkDispatcher::new(
        StoreTx::new(store.clone()),
        StoreTx::new(store.clone()),
        Arc::new(DummyApprovalTransport),
        Arc::new(FixedClock(2_000)),
        Arc::new(CountingIds::default()),
        fill_secret,
        Arc::new(|_| {}),
    );
    let grant = GrantApprovalLeaseRpc::request(Envelope {
        target: organization(),
        body: GrantApprovalLeaseRequest {
            operation_id: "019ac19f-aa00-7000-8000-00000000a808".parse().unwrap(),
            target: ApprovalLeaseTarget::WorkspaceRoot {
                workspace_id: WORKSPACE_ID.parse().unwrap(),
            },
            duration_preset: ApprovalLeaseDurationPreset::OneHour,
        },
    });
    let work = dispatcher
        .dispatch(
            &machine,
            grant,
            TypedCallCarrier::Session {
                vocabulary: MacVocabulary::CURRENT,
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        work.result,
        Ok(TypedCallResult::Refused {
            reason: LinkCallRefusal::WrongTarget
        })
    ));
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM approval_grant_leases")
            .await,
        0
    );
}

#[path = "session_create_transport_fixture.rs"]
mod transport_fixture;
use transport_fixture::{
    DummyApprovalTransport, ScriptedRemoteCreateTransport, StoreTx, fill_secret,
    fixture_provider_endpoint,
};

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
            working_folder: None,
            summary: None,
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
        .dispatch(
            machine,
            call,
            TypedCallCarrier::Session {
                vocabulary: central_link_protocol::MacVocabulary::CURRENT,
            },
        )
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
            Arc::new(|_| {}),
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
        Arc::new(|_| {}),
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
            Arc::new(|_| {}),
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
                    TypedCallCarrier::Session {
                        vocabulary: central_link_protocol::MacVocabulary::CURRENT,
                    },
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
