use super::{
    AttachmentGeneration, Dispose, Duration, Keep, LeaseLifetime, Receipt, Reply,
    SessionReadAddress, SideOpening,
};
use crate::registration_fixture::{RegistrationFixture, parent, session_ref};
use central_link_protocol::{CentralCall, CentralCallReply};
use fleet_rpc::Envelope;
use switchboard_session_store::side_session_records::SideSessionState;

fn opening(fixture: &RegistrationFixture) -> SideOpening {
    let address = |name: &str| SessionReadAddress {
        machine_id: fixture.attachment.machine_id.clone(),
        session_id: name.parse().unwrap(),
        attachment_generation: AttachmentGeneration::INITIAL,
    };
    SideOpening {
        id: "019f0000-0000-7000-8000-000000000021".parse().unwrap(),
        request: "019f0000-0000-7000-8000-000000000022".parse().unwrap(),
        lease: "019f0000-0000-7000-8000-000000000023".parse().unwrap(),
        owner: "019f0000-0000-7000-8000-000000000024".parse().unwrap(),
        workspace: Some(fixture.attachment.workspace_id.clone()),
        parent: address("original"),
        child: address("lead"),
        endpoint: parent().endpoint,
    }
}

#[tokio::test]
async fn lost_promotion_survives_offline_restart_archive_and_expiry_until_confirmed() {
    let mut fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    fixture
        .save_parent_credential(&registrar, None, "claude-local", false)
        .await;
    let side = opening(&fixture);
    let target = parent();
    registrar
        .store
        .lock()
        .await
        .reserve_side_binding(&side, registrar.now_ms())
        .await
        .unwrap();
    registrar
        .store
        .lock()
        .await
        .confirm_side_binding(&side, registrar.now_ms())
        .await
        .unwrap();
    let id = "019f0000-0000-7000-8000-000000000025".parse().unwrap();
    let change =
        registrar.change_side_session(&target, &side.child, &side.owner, &side.lease, &id, true);
    let lost = {
        let mut pending = std::pin::pin!(change);
        std::future::poll_fn(|cx| {
            assert!(pending.as_mut().poll(cx).is_pending());
            let Some(call) = fixture.expire_unanswered_call() else {
                return std::task::Poll::Pending;
            };
            let CentralCall::PromoteEphemeralSession(request) = call else {
                panic!("only promotion expected")
            };
            assert_eq!(request.body.agent_session_id, side.child.session_id);
            std::task::Poll::Ready(())
        })
        .await;
        pending.await.unwrap()
    };
    fixture.disconnect();
    assert_eq!(
        lost,
        Receipt::KeepPending {
            child: side.child.clone()
        }
    );
    drop(registrar);
    fixture.clock.advance(Duration::from_secs(1200)).unwrap();
    let registrar = fixture.open_registrar().await;
    registrar.reconcile_side_keep(&target).await.unwrap();
    {
        let mut store = registrar.store.lock().await;
        store
            .restart_side_follows(registrar.now_ms())
            .await
            .unwrap();
        store
            .dispose_side_children(&session_ref("original"), registrar.now_ms())
            .await
            .unwrap();
        assert!(
            store
                .sweep_side_sessions(registrar.now_ms())
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store.side_receipt(&side.owner, &id).await.unwrap(),
            Some((lost, Some(SideSessionState::Keeping)))
        );
    }
    let dispose = "019f0000-0000-7000-8000-000000000026".parse().unwrap();
    assert_eq!(
        registrar
            .change_side_session(
                &target,
                &side.child,
                &side.owner,
                &side.lease,
                &dispose,
                false
            )
            .await
            .unwrap(),
        Receipt::DisposeRefused(Dispose::KeepInProgress)
    );
    fixture.connect();
    let result = fixture
        .drive(
            registrar.side_result(&side.child, &side.owner, &id),
            |call| {
                let CentralCall::PromoteEphemeralSession(request) = call else {
                    panic!("only promotion expected")
                };
                CentralCallReply::PromoteEphemeralSession(Envelope {
                    target: request.target.clone(),
                    body: Reply::AlreadyPromoted {},
                })
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result,
        Some((
            Receipt::Kept {
                session: side.child
            },
            Some(SideSessionState::Kept)
        ))
    );
}

#[tokio::test]
async fn definite_refusal_rearms_only_an_unfollowed_child() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    let side = opening(&fixture);
    let target = parent();
    registrar
        .store
        .lock()
        .await
        .reserve_side_binding(&side, registrar.now_ms())
        .await
        .unwrap();
    registrar
        .store
        .lock()
        .await
        .confirm_side_binding(&side, registrar.now_ms())
        .await
        .unwrap();
    fixture.disconnect();
    let id = "019f0000-0000-7000-8000-000000000035".parse().unwrap();
    let answer = registrar
        .change_side_session(&target, &side.child, &side.owner, &side.lease, &id, true)
        .await
        .unwrap();
    assert_eq!(answer, Receipt::KeepRefused(Keep::RegistrationFailed));
    let mut store = registrar.store.lock().await;
    let row = store.side_session(&target).await.unwrap().unwrap();
    let now = registrar.now_ms();
    assert_eq!(
        row.lifetime,
        LeaseLifetime::Unfollowed {
            since_ms: now,
            expires_ms: now + 600000
        }
    );
    store
        .dispose_side_children(&session_ref("original"), now)
        .await
        .unwrap();
    assert_eq!(
        store.side_session(&target).await.unwrap().unwrap().lifetime,
        LeaseLifetime::Disposed
    );
}

#[tokio::test]
async fn side_timer_disposes_only_after_ten_unfollowed_minutes_offline() {
    use router_clock::ClockNow as _;
    use tokio_util::{sync::CancellationToken, task::TaskTracker};
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let side = opening(&fixture);
    let target = parent();
    fixture.disconnect();
    let mut store = registrar.store.lock().await;
    store
        .reserve_side_binding(&side, registrar.now_ms())
        .await
        .unwrap();
    store
        .confirm_side_binding(&side, registrar.now_ms())
        .await
        .unwrap();
    let row = store.side_session(&target).await.unwrap().unwrap();
    let clock = fixture.clock.clone();
    let follow = store
        .follow_side(&row, Box::new(move || clock.utc_now().timestamp_millis()))
        .await
        .unwrap();
    drop(follow);
    store.flush_side_disconnects().await.unwrap();
    drop(store);
    drop(registrar);
    fixture.clock.advance(Duration::from_secs(599)).unwrap();
    let registrar = fixture.open_registrar().await;
    let stop = CancellationToken::new();
    let tasks = TaskTracker::new();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    registrar
        .start_side_recovery(stop.clone(), &tasks, move |target| {
            tx.send(target).unwrap();
            std::future::ready(())
        })
        .await;
    let deadline = fixture.clock.monotonic_now().after(Duration::from_secs(1));
    fixture.clock.not_due_check_now(deadline).await;
    assert!(matches!(
        rx.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    assert!(matches!(
        registrar
            .store
            .lock()
            .await
            .side_session(&target)
            .await
            .unwrap()
            .unwrap()
            .lifetime,
        LeaseLifetime::Unfollowed { .. }
    ));
    fixture.clock.advance(Duration::from_secs(1)).unwrap();
    assert_eq!(rx.recv().await, Some(target.clone()));
    assert!(registrar.side_disposed(&target).await);
    stop.cancel();
    tasks.close();
    tasks.wait().await;
}

#[tokio::test]
async fn idle_recovery_never_arms_a_clock_wait_or_sweeps_again() {
    let fixture = RegistrationFixture::new().await;
    fixture.disconnect();
    let registrar = fixture.open_registrar().await;
    let stop = super::CancellationToken::new();
    let tasks = super::TaskTracker::new();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let checkpoint = fixture.clock.wait_checkpoint();
    registrar
        .run_side_recovery(
            stop.clone(),
            &tasks,
            |_| async { panic!("idle retirement") },
            move |delay| tx.send(delay).unwrap(),
        )
        .await;
    assert_eq!(rx.recv().await, Some(None));
    for _ in 0..6 {
        fixture.clock.advance(Duration::from_secs(600)).unwrap();
        tokio::task::yield_now().await;
    }
    assert!(
        fixture
            .clock
            .wait_registrations_since(checkpoint)
            .is_empty()
    );
    assert!(rx.is_empty());
    stop.cancel();
    tasks.close();
    tasks.wait().await;
}

#[tokio::test]
async fn disconnect_arms_one_exact_expiry_and_store_wake_interrupts_it() {
    use router_clock::ClockNow as _;
    let fixture = RegistrationFixture::new().await;
    fixture.disconnect();
    let registrar = fixture.open_registrar().await;
    let side = opening(&fixture);
    let target = parent();
    let stop = super::CancellationToken::new();
    let tasks = super::TaskTracker::new();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (retired, mut retirements) = tokio::sync::mpsc::unbounded_channel();
    let mut store = registrar.store.lock().await;
    store
        .reserve_side_binding(&side, registrar.now_ms())
        .await
        .unwrap();
    store
        .confirm_side_binding(&side, registrar.now_ms())
        .await
        .unwrap();
    let row = store.side_session(&target).await.unwrap().unwrap();
    let clock = fixture.clock.clone();
    let follow = store
        .follow_side(&row, Box::new(move || clock.utc_now().timestamp_millis()))
        .await
        .unwrap();
    drop(follow);
    store.flush_side_disconnects().await.unwrap();
    drop(store);
    drop(registrar);
    // Reopen before starting recovery so no opening notifications are pending.
    let registrar = fixture.open_registrar().await;
    let wake = registrar.store.lock().await.side_wake();
    registrar
        .run_side_recovery(
            stop.clone(),
            &tasks,
            move |target| {
                retired.send(target).unwrap();
                std::future::ready(())
            },
            move |wait| tx.send(wait).unwrap(),
        )
        .await;
    let deadline = fixture
        .clock
        .monotonic_now()
        .after(Duration::from_secs(600));
    fixture.clock.not_due_check_now(deadline).await;
    let wait = Some(Duration::from_secs(600));
    assert_eq!(rx.recv().await, Some(wait));
    let first = fixture
        .clock
        .active_waits()
        .into_iter()
        .find(|w| w.deadline == deadline)
        .unwrap();
    wake.notify_one();
    fixture.clock.wait_until_dropped(first.id).await;
    assert_eq!(rx.recv().await, Some(wait));
    fixture.clock.not_due_check_now(deadline).await;
    let checkpoint = fixture.clock.wait_checkpoint();
    fixture
        .clock
        .advance(Duration::from_millis(599_999))
        .unwrap();
    fixture.clock.not_due_check_now(deadline).await;
    assert!(!registrar.side_disposed(&target).await);
    assert!(retirements.is_empty());
    assert!(
        fixture
            .clock
            .wait_registrations_since(checkpoint)
            .is_empty()
    );
    fixture.clock.advance(Duration::from_millis(1)).unwrap();
    assert_eq!(retirements.recv().await, Some(target.clone()));
    assert!(registrar.side_disposed(&target).await);
    stop.cancel();
    tasks.close();
    tasks.wait().await;
}

#[tokio::test]
async fn refused_fork_replays_after_parent_becomes_available() {
    use switchboard_session_store::side_session_records::ForkRejection;
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let request = opening(&fixture);
    let attempt = async || {
        registrar
            .fork_side_session(
                &parent(),
                &request.child,
                &request.owner,
                &request.request,
                |_| panic!("unavailable parent or saved refusal must precede capability lookup"),
                |_, _| async { panic!("refusal must never call the provider") },
            )
            .await
            .unwrap()
    };
    let first = attempt().await;
    assert_eq!(first, Receipt::ForkRefused(ForkRejection::ChatNotLoaded));
    fixture.record_registered_parent(&registrar).await;
    assert_eq!(attempt().await, first);
}
