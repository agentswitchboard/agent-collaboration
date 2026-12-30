//! Exercise the actual SQLite queue, locked admission and sealed credentials with
//! Central's answers controlled at the call lane. The Host tests own file custody.
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock, atomic::Ordering},
    time::Duration,
};

use central_link_protocol::{
    CentralCall, CentralCallReply,
    person_link_rpc::{
        JoinRequestResolution, JoinRequestState, SessionActionApprovalRecord,
        SessionApprovalSubject,
    },
    session_action_approval_rpc::{SessionActionApprovalOp, SessionActionApprovalReply},
};
use fleet_identity_protocol::{
    HarnessKind, RegisterFleetSessionReply, RegisterMode, SessionCreator,
};
use fleet_rpc::Envelope;
use hegel::generators as gs;
use router_clock::ClockNow as _;
use switchboard_message_system::{
    SessionAdmissionApprovedPort,
    pending_session_admission_store::{NewPendingSessionAdmission, StoredInteractiveHarness},
};
use tokio_util::sync::CancellationToken;

use super::{
    ClaimSchedule, ClaimTrigger, Failure, Refusal, Selection, SessionAdmissionPushWake,
    is_transient_claim_failure,
};
use crate::{
    InteractiveSessionAdmissionService,
    interactive_session_admission::tests::RecordingBearers,
    registration_fixture::{
        CHILD_ID, OTHER_ID, PARENT_ID, RegistrationFixture, no_central_call, parent, parent_secret,
    },
};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Response {
    Pending,
    Locked,
    Approved,
    Used,
    Declined,
    WrongSubject,
    StaleEnrollment,
    Expired,
}

#[test]
fn generated_claim_outcomes_keep_only_retryable_work() {
    let choices = [
        Response::Pending,
        Response::Locked,
        Response::Approved,
        Response::Used,
        Response::Declined,
        Response::WrongSubject,
        Response::StaleEnrollment,
        Response::Expired,
    ];
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reached = BTreeMap::new();
    hegel::Hegel::new(|case| {
        let response = case.draw(gs::sampled_from(choices.to_vec()));
        let age = case.draw(gs::integers::<i64>().min_value(0).max_value(1200));
        runtime.block_on(check_claim(response, age));
        *reached.entry(response).or_insert(0_u64) += 1;
    })
    .settings(hegel::Settings::new().test_cases(64).seed(Some(0x5e72)))
    .run();
    println!("Claim outcomes, seed 0x5e72: {reached:?}");
    for response in choices {
        assert!(reached.contains_key(&response), "missing {response:?}");
    }
}

#[tokio::test]
async fn pending_expires_locally_after_ten_minutes_and_new_approval_is_checked_immediately() {
    check_claim(Response::Pending, 0).await;
    check_claim(Response::Approved, 2).await;
}

#[tokio::test]
async fn pushed_approval_checks_only_the_queued_matching_card() {
    for pruned_locally in [false, true] {
        Box::pin(check_pushed_claim(pruned_locally, 0, false)).await;
    }
}

#[tokio::test]
async fn pushed_claim_retries_lost_answers_then_recovers_or_parks() {
    Box::pin(check_pushed_claim(true, 3, false)).await;
    for failures in [1, 2, 3] {
        Box::pin(check_pushed_claim(false, failures, false)).await;
    }
}

#[tokio::test]
async fn sqlite_failure_preserves_the_targeted_push_for_retry() {
    Box::pin(check_pushed_claim(false, 1, true)).await;
}

async fn check_pushed_claim(pruned_locally: bool, failures: usize, sqlite_failure: bool) {
    let (fixture, mut socket) =
        RegistrationFixture::with_heartbeats(pruned_locally && failures == 3).await;
    let registrar = fixture.open_registrar().await;
    let credentials = registrar.interactive_sessions();
    let clock = fixture.clock.as_ref();
    let now = clock.utc_now();
    let root = tempfile::tempdir().unwrap();
    let service = InteractiveSessionAdmissionService::new(
        Arc::new(OnceLock::from(credentials.clone())),
        Arc::new(RecordingBearers::default()),
        parent().endpoint.service_id,
        CancellationToken::new(),
    )
    .with_pending_admission_store(root.path());
    service.reload_bearers().await.unwrap();
    let queue = service.pending.as_ref().unwrap();
    let enrollment = fixture.link().enrollment().clone();
    let owner: workspace_ids::PersonId = OTHER_ID.parse().unwrap();
    let pushed = NewPendingSessionAdmission {
        approval_id: CHILD_ID.parse().unwrap(),
        agent_session_id: "pushed".parse().unwrap(),
        endpoint_service_id: String::from(parent().endpoint.service_id),
        endpoint_id: "claude-local".to_owned(),
        harness: StoredInteractiveHarness::Claude,
        workspace_id: fixture.attachment.workspace_id.clone(),
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.as_str().to_owned(),
        organization_id: enrollment.organization_id.as_str().to_owned(),
        expires_at: now + chrono::Duration::minutes(15),
    };
    let waiting = NewPendingSessionAdmission {
        approval_id: OTHER_ID.parse().unwrap(),
        agent_session_id: "waiting".parse().unwrap(),
        ..pushed.clone()
    };
    let approved = SessionActionApprovalRecord {
        approval_id: pushed.approval_id.clone(),
        workspace_id: pushed.workspace_id.clone(),
        workspace_name: "Design".to_owned().try_into().unwrap(),
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.clone(),
        owner_person_id: owner.clone(),
        subject: SessionApprovalSubject::SessionAdmission {
            agent_session_id: pushed.agent_session_id.clone(),
            harness: HarnessKind::Claude,
        },
        state: JoinRequestState::Approved,
        resolution_reason: Some(JoinRequestResolution::ManagerApproved),
        decided_by_person_id: Some(owner),
        decided_at: Some(now),
        consumed_at: None,
        created_at: now,
        updated_at: now,
        expires_at: pushed.expires_at,
    };
    queue.enqueue(pushed.clone(), now).await;
    queue.enqueue(waiting.clone(), now).await;
    assert_eq!(queue.unexpired(now).await.unwrap().len(), 2);

    let settle = |call: &CentralCall| match call {
        CentralCall::SessionActionApproval(call) => {
            assert!(
                matches!(&call.body, SessionActionApprovalOp::CheckSessionActionApproval { approval_id } if approval_id == &pushed.approval_id)
            );
            CentralCallReply::SessionActionApproval(Envelope {
                target: call.target.clone(),
                body: SessionActionApprovalReply::Status {
                    approval: Box::new(approved.clone()),
                },
            })
        }
        CentralCall::RegisterFleetSession(call) => {
            assert!(
                matches!(&call.body.creator, SessionCreator::SessionAdmissionApproval { approval_id } if approval_id == &pushed.approval_id)
            );
            CentralCallReply::RegisterFleetSession(Envelope {
                target: call.target.clone(),
                body: RegisterFleetSessionReply::Registered {
                    central_session_id: PARENT_ID.parse().unwrap(),
                    address: workspace_ids::SessionRef {
                        machine_id: enrollment.machine_id.clone(),
                        session_id: pushed.agent_session_id.clone(),
                    },
                    secret: parent_secret(),
                },
            })
        }
        _ => no_central_call(call),
    };
    if failures == 3 {
        // Isolate a live push from the initial snapshot and its queued notification.
        let warnings = root.path().join("admission-warnings.log");
        let _capture = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .without_time()
                .with_ansi(false)
                .with_max_level(tracing::Level::WARN)
                .with_writer(std::fs::File::create(&warnings).unwrap())
                .finish(),
        );
        queue.remove(&waiting.approval_id).await.unwrap();
        queue.changed.notified().await;
        let wake = SessionAdmissionPushWake::default();
        let mut reconciler = std::pin::pin!(super::reconcile(&service, Some(&wake), clock));
        let expiry = clock.monotonic_now().after(Duration::from_secs(900));
        let mut pending = approved.clone();
        pending.state = JoinRequestState::Pending;
        pending.resolution_reason = None;
        pending.decided_at = None;
        pending.decided_by_person_id = None;
        fixture
            .drive(
                async {
                    tokio::select! {
                        () = &mut reconciler => panic!("reconciler exited"),
                        () = clock.not_due_check_now(expiry) => {}
                    }
                },
                |call| {
                    let CentralCall::SessionActionApproval(request) = call else {
                        panic!("unexpected call")
                    };
                    CentralCallReply::SessionActionApproval(Envelope {
                        target: request.target.clone(),
                        body: SessionActionApprovalReply::Status {
                            approval: Box::new(pending.clone()),
                        },
                    })
                },
            )
            .await;
        wake.notify_approved(pushed.approval_id.clone());
        for delay in [5, 30, 0] {
            let call = std::future::poll_fn(|cx| {
                assert!(reconciler.as_mut().poll(cx).is_pending());
                fixture
                    .expire_unanswered_call()
                    .map_or(std::task::Poll::Pending, std::task::Poll::Ready)
            })
            .await;
            assert!(matches!(call, CentralCall::SessionActionApproval(_)));
            assert!(
                std::future::poll_fn(|cx| std::task::Poll::Ready(reconciler.as_mut().poll(cx)))
                    .await
                    .is_pending()
            );
            let log = std::fs::read_to_string(&warnings).unwrap();
            assert_eq!(
                log.lines()
                    .filter(|line| line.contains("WARN")
                        && line.contains("pending admissions still unavailable"))
                    .count(),
                usize::from(delay == 0),
            );
            let step = Duration::from_secs(delay);
            if delay > 0 {
                assert!(clock.has_not_due_check_now(clock.monotonic_now().after(step)));
                if pruned_locally && delay == 30 {
                    for seconds in [5, 20] {
                        clock.advance(Duration::from_secs(seconds)).unwrap();
                        socket.as_mut().unwrap().heartbeat().await.unwrap();
                    }
                    clock.advance(Duration::from_secs(5)).unwrap();
                } else {
                    clock.advance(step).unwrap();
                    if pruned_locally {
                        socket.as_mut().unwrap().heartbeat().await.unwrap();
                    }
                }
            }
        }
        assert_eq!(
            clock
                .active_waits()
                .iter()
                .map(|w| w.deadline)
                .collect::<Vec<_>>(),
            if pruned_locally {
                vec![clock.monotonic_now(), expiry]
            } else {
                vec![expiry]
            }
        );
        if pruned_locally {
            assert_eq!(socket.as_ref().unwrap().calls().owed_slots_for_test(), 1);
            socket.as_mut().unwrap().heartbeat().await.unwrap();
            for _ in 0..3 {
                assert!(
                    std::future::poll_fn(|cx| std::task::Poll::Ready(reconciler.as_mut().poll(cx)))
                        .await
                        .is_pending()
                );
                assert!(fixture.expire_unanswered_call().is_none());
                clock.advance(Duration::from_secs(20)).unwrap();
                socket.as_mut().unwrap().heartbeat().await.unwrap();
            }
            // The mark clears on settlement, before the final SQLite delete.
            // Keep driving the reconciler until it releases the queue lock too.
            fixture
                .drive(
                    async {
                        tokio::select! {
                            biased;
                            () = &mut reconciler => panic!("reconciler exited"),
                            () = async {
                                while socket.as_ref().unwrap().calls().owed_slots_for_test() != 0 {
                                    tokio::task::yield_now().await;
                                }
                                assert!(queue.unexpired(clock.utc_now()).await.unwrap().is_empty());
                            } => {}
                        }
                    },
                    settle,
                )
                .await;
            assert!(
                credentials
                    .holds_credential(&pushed.agent_session_id)
                    .await
                    .unwrap()
            );
            return;
        }
        clock.advance(Duration::from_secs(600)).unwrap();
        assert!(
            std::future::poll_fn(|cx| std::task::Poll::Ready(reconciler.as_mut().poll(cx)))
                .await
                .is_pending()
        );
        assert!(fixture.expire_unanswered_call().is_none());
        let remaining = queue.unexpired(clock.utc_now()).await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].approval_id, pushed.approval_id);
        return;
    }
    let mut schedule = ClaimSchedule::default();
    let local_expiry = clock.monotonic_now().after(Duration::from_secs(900));
    if pruned_locally {
        let due = fixture
            .drive(
                schedule.sweep(queue, &service, clock, ClaimTrigger::LocalExpiry),
                no_central_call,
            )
            .await
            .unwrap();
        assert_eq!(due, Some(local_expiry));
    }
    let wake = SessionAdmissionPushWake::default();
    wake.notify_approved(pushed.approval_id.clone());
    wake.notify_approved(PARENT_ID.parse().unwrap()); // No queued row for this hint.
    let mut trigger = ClaimTrigger::Pushed(wake.take_notified_approvals().await);
    for delay in [5, 30].into_iter().take(failures) {
        if sqlite_failure {
            use sqlx::Connection;
            let mut db = sqlx::SqliteConnection::connect_with(
                &sqlx::sqlite::SqliteConnectOptions::new().filename(
                    root.path()
                        .join(switchboard_message_system::MACHINE_LOCAL_DATABASE),
                ),
            )
            .await
            .unwrap();
            sqlx::query("ALTER TABLE pending_session_admissions RENAME TO offline_admissions")
                .execute(&mut db)
                .await
                .unwrap();
            assert!(
                fixture
                    .drive(
                        schedule.sweep(queue, &service, clock, trigger),
                        no_central_call
                    )
                    .await
                    .is_err()
            );
            sqlx::query("ALTER TABLE offline_admissions RENAME TO pending_session_admissions")
                .execute(&mut db)
                .await
                .unwrap();
            db.close().await.unwrap();
        } else {
            let mut sweep = std::pin::pin!(schedule.sweep(queue, &service, clock, trigger));
            let call = std::future::poll_fn(|cx| {
                assert!(sweep.as_mut().poll(cx).is_pending());
                fixture
                    .expire_unanswered_call()
                    .map_or(std::task::Poll::Pending, std::task::Poll::Ready)
            })
            .await;
            assert!(
                matches!(call, CentralCall::SessionActionApproval(request) if matches!(&request.body,SessionActionApprovalOp::CheckSessionActionApproval {approval_id} if approval_id == &pushed.approval_id))
            );
            fixture.drive(sweep, no_central_call).await.unwrap();
        }
        let step = Duration::from_secs(delay);
        assert_eq!(schedule.retry_due, Some(clock.monotonic_now().after(step)));
        clock.advance(step).unwrap();
        trigger = ClaimTrigger::BoundedRetry;
    }
    let before_success = clock.utc_now();
    let due = fixture
        .drive(schedule.sweep(queue, &service, clock, trigger), settle)
        .await
        .unwrap();
    assert_eq!(clock.utc_now(), before_success);
    assert_eq!(schedule.retry_due, None);
    assert_eq!(due, Some(local_expiry));
    assert!(
        credentials
            .holds_credential(&pushed.agent_session_id)
            .await
            .unwrap()
    );
    assert!(
        !credentials
            .holds_credential(&waiting.agent_session_id)
            .await
            .unwrap()
    );
    let rows = queue.unexpired(now).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows.first().unwrap().approval_id, waiting.approval_id);
}

#[test]
fn link_change_is_transient_but_enrollment_mismatch_is_permanent() {
    use crate::machine_workspace_read::link_error;
    use switchboard_message_system::CentralWorkRefusalStatus as Status;

    assert_eq!(
        link_error(Status::EnrollmentMismatch),
        Selection::EnrollmentMismatch
    );
    assert_eq!(
        link_error(Status::LinkChanged),
        Selection::CentralLinkUnavailable
    );
}

enum LinkChange {
    Retiring,
    Replaced,
}

#[tokio::test]
async fn retiring_socket_mid_claim_preserves_approval_until_reconnect() {
    check_claim_with_link_change(Response::Approved, 0, Some(LinkChange::Retiring)).await;
}

#[tokio::test]
async fn replaced_socket_mid_claim_preserves_approval_until_reconnect() {
    check_claim_with_link_change(Response::Approved, 0, Some(LinkChange::Replaced)).await;
}

async fn check_claim(response: Response, age: i64) {
    check_claim_with_link_change(response, age, None).await;
}

async fn check_claim_with_link_change(response: Response, age: i64, change: Option<LinkChange>) {
    let mut fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let manual_clock = fixture.clock.clone();
    let clock = manual_clock.as_ref();
    let now = clock.utc_now();
    let root = tempfile::tempdir().unwrap();
    let bearers = Arc::new(RecordingBearers::default());
    let credentials = registrar.interactive_sessions();
    let service = InteractiveSessionAdmissionService::new(
        Arc::new(OnceLock::from(credentials.clone())),
        bearers.clone(),
        parent().endpoint.service_id,
        CancellationToken::new(),
    )
    .with_pending_admission_store(root.path());
    service.reload_bearers().await.unwrap();
    let queue = service.pending.as_ref().unwrap();
    let enrollment = fixture.link().enrollment().clone();
    let agent_session_id = "lead".parse::<workspace_ids::SessionId>().unwrap();
    let owner: workspace_ids::PersonId = OTHER_ID.parse().unwrap();
    let mut approval = SessionActionApprovalRecord {
        approval_id: CHILD_ID.parse().unwrap(),
        workspace_id: fixture.attachment.workspace_id.clone(),
        workspace_name: "Design".to_owned().try_into().unwrap(),
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.clone(),
        owner_person_id: owner.clone(),
        subject: SessionApprovalSubject::SessionAdmission {
            agent_session_id: agent_session_id.clone(),
            harness: HarnessKind::Claude,
        },
        state: JoinRequestState::Approved,
        resolution_reason: Some(JoinRequestResolution::ManagerApproved),
        decided_by_person_id: Some(owner),
        decided_at: Some(now),
        consumed_at: None,
        created_at: now - chrono::Duration::seconds(age),
        updated_at: now,
        expires_at: now + chrono::Duration::minutes(15),
    };
    if response == Response::Pending && age == 0 {
        approval.expires_at = now + chrono::Duration::minutes(10);
    }
    let mut row = NewPendingSessionAdmission {
        approval_id: approval.approval_id.clone(),
        agent_session_id: agent_session_id.clone(),
        endpoint_service_id: String::from(parent().endpoint.service_id),
        endpoint_id: "claude-local".to_owned(),
        harness: StoredInteractiveHarness::Claude,
        workspace_id: approval.workspace_id.clone(),
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.as_str().to_owned(),
        organization_id: enrollment.organization_id.as_str().to_owned(),
        expires_at: approval.expires_at,
    };
    match response {
        Response::Pending => {
            approval.state = JoinRequestState::Pending;
            approval.resolution_reason = None;
            approval.decided_by_person_id = None;
            approval.decided_at = None;
        }
        Response::Locked => fixture.key.0.store(true, Ordering::SeqCst),
        Response::Used => approval.consumed_at = Some(now),
        Response::Approved => {}
        Response::Declined => {
            approval.state = JoinRequestState::Declined;
            approval.resolution_reason = Some(JoinRequestResolution::ManagerDeclined);
        }
        Response::WrongSubject => {
            approval.subject = SessionApprovalSubject::SessionAdmission {
                agent_session_id: "different".parse().unwrap(),
                harness: HarnessKind::Claude,
            }
        }
        Response::StaleEnrollment => row.enrollment_id = OTHER_ID.to_owned(),
        Response::Expired => row.expires_at = now,
    }
    queue.enqueue(row, approval.created_at).await;
    let before = queue
        .unexpired(now - chrono::Duration::nanoseconds(1))
        .await
        .unwrap();
    assert_eq!(before.len(), 1);
    if response == Response::Pending && age == 0 {
        // Drive the real task, including the queue signal already pending at registration.
        // Reading at the original timestamp cannot itself prune the expired card.
        let expires = clock.monotonic_now().after(Duration::from_secs(600));
        let mut checks = 0;
        fixture
            .drive(
                async {
                    tokio::select! {
                        biased;
                        () = super::reconcile(&service,None,clock) => panic!("reconciler stopped"),
                        () = async {
                            clock.not_due_check_now(expires).await;
                            clock.advance(Duration::from_secs(600)).unwrap();
                            while !queue.unexpired(now).await.unwrap().is_empty() {
                                tokio::task::yield_now().await;
                            }
                        } => {}
                    }
                },
                |call| {
                    checks += 1;
                    assert_eq!(
                        clock.utc_now(),
                        now,
                        "the expiry timer must never call Central"
                    );
                    let CentralCall::SessionActionApproval(call) = call else {
                        panic!("unexpected admission RPC")
                    };
                    CentralCallReply::SessionActionApproval(Envelope {
                        target: call.target.clone(),
                        body: SessionActionApprovalReply::Status {
                            approval: Box::new(approval.clone()),
                        },
                    })
                },
            )
            .await;
        assert_eq!(checks, 1);
        return;
    }
    let mut schedule = ClaimSchedule::default();
    let mut trigger = ClaimTrigger::Queued;
    if let Some(change) = change {
        let original = fixture.link();
        {
            // Deliver the approved card, then change the socket before the reader resumes.
            let answered = tokio::sync::Notify::new();
            let mut sweep = Box::pin(schedule.sweep(queue, &service, clock, trigger));
            tokio::select! {
                biased;
                () = answered.notified() => {}
                result = fixture.drive(&mut sweep, |call| {
                    let CentralCall::SessionActionApproval(call) = call else {
                        panic!("expected admission card read")
                    };
                    answered.notify_one();
                    CentralCallReply::SessionActionApproval(Envelope {
                        target: call.target.clone(),
                        body: SessionActionApprovalReply::Status { approval: Box::new(approval.clone()) },
                    })
                }) => panic!("claim finished before the link changed: {result:?}"),
            }
            match change {
                LinkChange::Retiring => {
                    fixture.request_retirement(&original);
                    assert!(
                        matches!(credentials.calls.registered_link(), Err(r) if r.status == switchboard_message_system::CentralWorkRefusalStatus::LinkChanged)
                    );
                }
                LinkChange::Replaced => {
                    fixture.disconnect();
                    fixture.connect();
                }
            }
            fixture.drive(sweep, no_central_call).await.unwrap();
        }
        assert_eq!(queue.unexpired(now).await.unwrap(), before);
        assert!(
            !credentials
                .holds_credential(&agent_session_id)
                .await
                .unwrap()
        );
        if matches!(change, LinkChange::Retiring) {
            fixture.disconnect();
            fixture.connect();
        }
        assert_ne!(fixture.link(), original);
        assert_eq!(fixture.link().enrollment(), original.enrollment());
        trigger = ClaimTrigger::Reconnected;
    }
    let mut registrations = 0;
    let mut checks = 0;
    let deadline = fixture.drive(schedule.sweep(queue, &service, clock, trigger), |call| match call {
        CentralCall::SessionActionApproval(call) => {
            checks += 1;
            assert!(matches!(&call.body, SessionActionApprovalOp::CheckSessionActionApproval {approval_id} if approval_id == &approval.approval_id));
            CentralCallReply::SessionActionApproval(Envelope {
                target: call.target.clone(),
                body: SessionActionApprovalReply::Status { approval: Box::new(approval.clone()) },
            })
        }
        CentralCall::RegisterFleetSession(call) => {
            registrations += 1;
            assert!(matches!(&call.body.creator, SessionCreator::SessionAdmissionApproval {approval_id} if approval_id == &approval.approval_id));
            let already_used = response == Response::Used && registrations == 1;
            assert_eq!(matches!(call.body.mode, RegisterMode::CrashRecovery {}), registrations == 2);
            CentralCallReply::RegisterFleetSession(Envelope {
                target: call.target.clone(),
                body: if already_used {
                    RegisterFleetSessionReply::AlreadyRegistered {}
                } else {
                    RegisterFleetSessionReply::Registered {
                        central_session_id: PARENT_ID.parse().unwrap(),
                        address: workspace_ids::SessionRef {
                            machine_id: enrollment.machine_id.clone(), session_id: agent_session_id.clone(),
                        },
                        secret: parent_secret(),
                    }
                },
            })
        }
        _ => panic!("unexpected RPC"),
    }).await.unwrap();
    let retry = matches!(response, Response::Pending | Response::Locked);
    let admitted = matches!(response, Response::Approved | Response::Used);
    assert_eq!(
        checks > 0,
        !matches!(response, Response::Expired | Response::StaleEnrollment)
    );
    assert_eq!(
        registrations,
        if response == Response::Used {
            2
        } else {
            usize::from(admitted)
        }
    );
    assert_eq!(
        credentials
            .holds_credential(&agent_session_id)
            .await
            .unwrap(),
        admitted
    );
    assert_eq!(
        bearers
            .calls()
            .iter()
            .filter(|call| call.starts_with("issue "))
            .count(),
        usize::from(admitted)
    );
    let after = queue.unexpired(clock.utc_now()).await.unwrap();
    if retry {
        assert_eq!(after, before);
        assert_eq!(
            deadline,
            Some(clock.monotonic_now().after(Duration::from_secs(900)))
        );
        clock.advance(Duration::from_secs(600)).unwrap();
        let expiry = fixture
            .drive(
                schedule.sweep(queue, &service, clock, ClaimTrigger::LocalExpiry),
                no_central_call,
            )
            .await
            .unwrap();
        assert_eq!(expiry, deadline);
        clock.advance(Duration::from_secs(300)).unwrap();
        assert_eq!(
            fixture
                .drive(
                    schedule.sweep(queue, &service, clock, ClaimTrigger::LocalExpiry),
                    no_central_call
                )
                .await
                .unwrap(),
            None
        );
        assert!(queue.unexpired(now).await.unwrap().is_empty());
    } else {
        assert!(after.is_empty());
        assert_eq!(deadline, None);
    }
}

#[test]
fn retry_preserves_unfinished_admissions_but_not_permanent_refusals() {
    for refusal in [
        Refusal::NotReady,
        Refusal::Retired,
        Refusal::StoredSessionsUnreadable(Failure::Store),
        Failure::Selection(Selection::NotReached).into(),
        Failure::Selection(Selection::Storage).into(),
        Failure::CredentialNotSaved.into(),
        Failure::KeyUnavailable.into(),
    ] {
        assert!(is_transient_claim_failure(&refusal), "{refusal:?}");
    }
    for refusal in [
        Failure::Selection(Selection::EnrollmentUnreadable).into(),
        Failure::ApprovalMismatch.into(),
        Failure::CredentialUnreadable.into(),
        Failure::ManagedSession.into(),
    ] {
        assert!(!is_transient_claim_failure(&refusal), "{refusal:?}");
    }
}
