//! Drive a saved-session race against the load fixture.
use super::*;

#[derive(Default)]
struct WakeRetry(Notify);
impl crate::NoticeDeliveryPauses for WakeRetry {
    fn before_retain(&self, _: &ApprovalRequestId) -> BoxFuture<'static, ()> {
        Box::pin(std::future::ready(()))
    }
    fn before_drain_submits(&self, _: &[ApprovalRequestId]) -> BoxFuture<'static, ()> {
        Box::pin(std::future::ready(()))
    }
    fn before_drain_settles(
        &self,
        _: &[ApprovalRequestId],
        _: provider_session_machines::approval_notice_queue::DrainSettlement,
    ) -> BoxFuture<'static, ()> {
        Box::pin(std::future::ready(()))
    }
    fn wake_retry_scheduled(&self, session: &CentralSessionId) {
        assert_eq!(session, &central());
        self.0.notify_one();
    }
}

pub(super) async fn wake_after_save(change: SavedChange) {
    let rig = LoadRig::start(false).await;
    let mut credentials = CredentialsStore::open_in_directory(rig.root.path())
        .await
        .unwrap();
    let write = SessionCredentialWrite::new(
        central(),
        MACHINE.parse().unwrap(),
        ORG.to_owned(),
        ENROLLMENT.to_owned(),
        WORKSPACE.parse().unwrap(),
        StoredCredentialHarness::Cursor,
        String::from(rig.target.endpoint.service_id.clone()),
        String::from(rig.target.endpoint.endpoint_id.clone()),
        SESSION.parse().unwrap(),
        vec![1, 2, 3, 4],
    )
    .unwrap();
    credentials
        .save_session_credential(&write, rig.clock.utc_now().timestamp_millis())
        .await
        .unwrap();
    let slot = Arc::new(OnceLock::from(Arc::new(Mutex::new(credentials))));
    let messages = if change == SavedChange::Revoked {
        rig.save(change).await;
        let mut store = rig.store.lock().await;
        assert_eq!(
            store
                .session_state_with_closures_by_id(&SESSION.parse().unwrap())
                .await
                .unwrap(),
            Some((SessionDesiredState::Open, 0))
        );
        assert!(matches!(
            store
                .provider_registration_state(&rig.target)
                .await
                .unwrap(),
            Some(switchboard_session_store_contracts::ProviderRegistrationState::Ended { .. })
        ));
        drop(store);
        let messages = offline_messages(&rig);
        install_registration(
            &rig.supervisor,
            rig.store.clone(),
            &messages,
            slot.get().unwrap().clone(),
            rig.root.path(),
        )
        .await;
        Some(messages)
    } else {
        None
    };
    let book = NoticeBook::default();
    let (give_up, mut given_up) = mpsc::unbounded_channel();
    let bridge = Arc::new(CompositeWakeBridge {
        supervisor: rig.supervisor.clone(),
        store: Arc::downgrade(&rig.store),
        ownership: rig.ownership.clone(),
        book: book.clone(),
        machine: Some(MACHINE.parse().unwrap()),
        lookup: credentials_lookup(slot.clone()),
        claude: MockTerminal::answering(Answer::NotHere, Arc::default(), 1),
        claude_check: Arc::new(|_, _| panic!("Cursor never checks a Claude terminal")),
        codex: codex_tier(Answer::NotHere, Arc::default(), 2),
        fallback: Some(Arc::new(Fallback(give_up))),
        clock: rig.clock.clone(),
    });
    let retry = Arc::new(WakeRetry::default());
    let port = rig
        .supervisor
        .approval_notice_delivery_port_with_wake_and_pauses(
            slot,
            book,
            Some(bridge.clone()),
            Some(retry.clone()),
        );
    let request: ApprovalRequestId = "019c0000-0000-7000-8000-00000000aa07".parse().unwrap();
    let answer = port
        .wake_if_managed(central(), request.clone(), WakeStartMode::LoadNow)
        .await;
    if let Some(messages) = messages {
        assert_eq!(answer, Answer::NotHere);
        assert!(matches!(
            bridge.check_saved_state(&rig.target).await,
            WakeSavedStateCheck::ClosedOrArchived
        ));
        assert!(rig.supervisor.owner_session_snapshot(&rig.target).is_none());
        rig.supervisor.shutdown().await.unwrap();
        assert!(!rig.root.path().join("wire.jsonl").exists());
        assert_eq!(
            messages.close().await,
            switchboard_message_system::CloseReport::Closed
        );
        return;
    }
    assert_eq!(answer, Answer::Kept);
    rig.ownership.arrived.notified().await;
    rig.save(change).await;
    rig.ownership.release.notify_one();
    let closed = change != SavedChange::Pending;
    tokio::select! {
        ids = given_up.recv() => {
            assert!(closed, "pending settlement gave up the retained wake");
            assert_eq!(ids,Some(vec![request]));
        }
        () = retry.0.notified() => assert!(!closed, "a closed session scheduled a retry"),
    }
    assert!(matches!(
        (closed, bridge.check_saved_state(&rig.target).await),
        (true, WakeSavedStateCheck::ClosedOrArchived) | (false, WakeSavedStateCheck::Unreadable)
    ));
    rig.assert_no_load(closed).await;
}
