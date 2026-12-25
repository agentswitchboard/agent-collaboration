//! Suspend polling of the real log writer, leaving staging and the inbox free.
use super::*;

pub(super) struct WriterGate {
    holds: mpsc::UnboundedSender<oneshot::Receiver<()>>,
    worker: tokio::task::JoinHandle<()>,
}

impl WriterGate {
    // These fixtures all run on a current-thread runtime. The biased select
    // checks for a hold before the writer can take its next request.
    pub(super) fn hold(&self) -> (oneshot::Sender<()>, Arc<()>) {
        let (release, wait) = oneshot::channel();
        self.holds.send(wait).expect("writer task is running");
        held_by_test(release)
    }

    pub(super) async fn end_without_saving(self) {
        self.worker.abort();
        assert!(self.worker.await.unwrap_err().is_cancelled());
    }

    pub(super) async fn finish(self) {
        drop(self.holds);
        self.worker.await.expect("writer exited cleanly");
    }
}

pub(super) async fn load_with_writer_gate(
    controls: ScriptControls,
) -> (ScriptedSession, Arc<SessionLogWriter>, WriterGate) {
    let fixture = StoreFixture::new(Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = fixture.record_session(SCRIPTED_SESSION).await;
    let (log, gate) = open_gated_writer(&fixture).await;
    let setup = start_recorded_session(fixture, target, &log, controls).await;
    (setup, log, gate)
}

pub(super) async fn open_gated_writer(
    fixture: &StoreFixture<router_clock::ManualClock>,
) -> (Arc<SessionLogWriter>, WriterGate) {
    let path = fixture
        .path
        .with_file_name(switchboard_session_events::SESSION_LOG_FILE_NAME);
    let (log, task) = SessionLogWriter::open(&path, fixture.clock.clone(), Default::default())
        .await
        .unwrap();
    log.run_startup_recovery().await.unwrap();
    let (holds, mut requests) = mpsc::unbounded_channel::<oneshot::Receiver<()>>();
    let worker = tokio::spawn(async move {
        let stop = CancellationToken::new();
        let writer = task.run(stop.clone());
        tokio::pin!(writer);
        loop {
            tokio::select! {
                biased;
                hold = requests.recv() => match hold {
                    Some(released) => { let _dropped = released.await; }
                    None => {
                        stop.cancel();
                        writer.await;
                        return;
                    }
                },
                () = &mut writer => panic!("writer stopped before test shutdown"),
            }
        }
    });
    (log, WriterGate { holds, worker })
}

pub(super) async fn wait_for_writer_backlog(log: &SessionLogWriter) {
    within_steps(250_000, "a write handed to the paused log writer", async {
        while log.is_idle() {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_limits_pause_for_real_saves_but_still_detect_a_stalled_owner_under_hold() {
    within_steps(500_000, "writer step accounting", async {
        let (setup, log, gate) = load_with_writer_gate(ScriptControls::default()).await;
        let _reader = attach_after_load(&setup).await;
        assert!(log.is_idle());
        assert!(count_scheduler_step());
        let held = gate.hold();
        let mut write = Box::pin(probe_save(&log, "step-accounting"));
        assert!(futures_util::poll!(&mut write).is_pending());
        assert!(!log.is_idle());
        assert!(
            count_scheduler_step(),
            "an intentional gate cannot hide a deadlock"
        );
        drop(held);
        // No yield since releasing the gate, so the writer still has work.
        assert!(!count_scheduler_step());
        within_steps(250_000, "nested writer limit", async {
            assert!(!count_scheduler_step());
            write.await.unwrap();
        })
        .await;
        assert!(log.is_idle());
        assert!(count_scheduler_step());
        setup.door.shutdown().await;
        gate.finish().await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn reader_between_live_report_and_load_replay_gets_resync_then_closed() {
    within_steps(
        2_000_000,
        "reader across load replay",
        observe_load_replay(),
    )
    .await;
}

async fn observe_load_replay() {
    use tokio::sync::broadcast::error::RecvError;

    let fixture = StoreFixture::new(Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = fixture.record_session(SCRIPTED_SESSION).await;
    let (log, gate) = open_gated_writer(&fixture).await;
    let mut setup = prepare_recorded_session(fixture, target, &log, ScriptControls::default());
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let owner = setup
        .door
        .open(setup.target.clone(), Default::default())
        .unwrap();
    let (prepared, activate) = setup.preparation.pause_restore();
    let (history, writer) = {
        let restore = setup.restore(&owner);
        tokio::pin!(restore);
        tokio::select! {
            ready = prepared => ready.expect("restore paused before activation"),
            () = &mut restore => panic!("restore completed before activation"),
        }
        // Exclude the initial owner rebase as the cause of the reset.
        wait_for_settled_publications(&owner).await;
        let writer = gate.hold();
        // Replay has no lasting facts. Also hold the staging lock so it
        // cannot rotate the history before the reader queues its attach.
        let history = setup.hub.hold_history_for_test(board.clone()).await;
        activate.send(()).unwrap();
        restore.await;
        (history, writer)
    };
    setup
        .observe(|event| matches!(event, ScriptObservation::LiveReported))
        .await;
    let before = owner.snapshots().borrow().clone();
    assert!(matches!(before.lifecycle, SessionLifecycle::Live { .. }));
    assert!(!owner.publications_settled_for_test());
    let (early, ()) = tokio::join!(biased;
        setup.hub.attach_loaded_live(&board),
        async { drop(history); }
    );
    let mut early = early.unwrap();
    drop(writer);
    let first = early.receiver.recv().await;
    let second = early.receiver.recv().await;
    let after = owner.snapshots().borrow().clone();
    eprintln!(
        "early reader epoch={}, first={first:?}, second={second:?}, publication={:?}, lifecycle={:?}",
        early.epoch,
        owner.save_status_for_test(),
        after.lifecycle
    );
    assert_eq!(
        first.unwrap().event,
        SessionEvent::ResyncRequired {
            replay_epoch: early.epoch + 1
        }
    );
    assert!(matches!(second, Err(RecvError::Closed)));
    assert_eq!(after.owner, before.owner);
    assert_eq!(after.lifecycle, before.lifecycle);
    assert_eq!(owner.save_status_for_test().lost, 0);

    // Inspect the replacement epoch separately. Both replayed items must
    // have been applied, which a rejected projection cannot establish.
    wait_for_settled_publications(&owner).await;
    let applied = setup.hub.attach_loaded_live(&board).await.unwrap();
    assert_eq!(applied.epoch, early.epoch + 1);
    let texts: Vec<_> = applied
        .snapshot
        .iter()
        .filter_map(|entry| match &entry.event {
            SessionEvent::ItemStarted { item } => item.text.as_deref(),
            _ => None,
        })
        .collect();
    eprintln!(
        "new epoch={}, items={texts:?}, publication={:?}",
        applied.epoch,
        owner.save_status_for_test()
    );
    assert_eq!(texts, [REPLAY_TEXTS[0], REPLAY_TEXTS[1], LIVE_TEXT]);
    assert_eq!(owner.save_status_for_test().unsaved, 0);
    assert_eq!(owner.save_status_for_test().lost, 0);
    setup.door.shutdown().await;
    gate.finish().await;
}
