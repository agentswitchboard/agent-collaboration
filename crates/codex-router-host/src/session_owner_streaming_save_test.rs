//! Three live owners share the Host's writer and draft journal across slow commits.
use super::*;
use provider_session_machines::harness_lifecycle::{SessionObservation, StreamTurn};
use router_clock::{ManualClock, RuntimeClock};
use session_event_model::{
    DraftItemBody, ItemCorrelation, ItemFamily, SourceItemKey, TypedItemFact,
};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use switchboard_session_events::{
    BUSY_RECOVERY_PROBE_INTERVAL, DRAFT_SAVE_TICK, DraftLayoutRollout, LivePartKind,
    LiveTextAddition, SessionLiveChange, SessionLiveCut, session_log_input,
};
use switchboard_session_log::{SessionLogFaultPoint, SessionLogStore, StoredSessionLogEvent};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemId,
};
use tokio::sync::{broadcast::error::TryRecvError, watch};

type Release = std::sync::mpsc::Sender<()>;

struct SlowDisk {
    clock: Arc<ManualClock>,
    lose: Arc<AtomicBool>,
    hold: Arc<Mutex<Option<oneshot::Sender<Release>>>>,
    commits: watch::Receiver<()>,
}

impl SlowDisk {
    async fn open(
        clock: Arc<ManualClock>,
        path: &std::path::Path,
        stall: Duration,
    ) -> (Self, SessionLogStore) {
        let (committed, commits) = watch::channel(());
        let disk = Self {
            clock: clock.clone(),
            lose: Arc::default(),
            hold: Arc::default(),
            commits,
        };
        let hold = disk.hold.clone();
        let draft_in_group = AtomicBool::new(false);
        let store = SessionLogStore::open(path)
            .await
            .unwrap()
            .with_lost_answer_for_test(disk.lose.clone())
            .with_probe(Box::new(move |point| match point {
                SessionLogFaultPoint::GroupBegun => draft_in_group.store(false, Ordering::Relaxed),
                SessionLogFaultPoint::DraftSaved => draft_in_group.store(true, Ordering::Relaxed),
                SessionLogFaultPoint::BeforeCommit => {
                    // Only the isolated writer thread blocks. The owners keep handling input.
                    let gate = if draft_in_group.load(Ordering::Relaxed) {
                        hold.lock().unwrap().take()
                    } else {
                        None
                    };
                    if let Some(entered) = gate {
                        let (release, wait) = std::sync::mpsc::channel();
                        if entered.send(release).is_ok() {
                            let _released = wait.recv();
                        }
                    }
                    clock.advance(stall).unwrap();
                }
                SessionLogFaultPoint::AfterCommit => committed.send_replace(()),
                _ => {}
            }));
        (disk, store)
    }

    async fn close_window(&mut self) {
        self.clock
            .not_due_check_now(self.clock.monotonic_now().after(DRAFT_SAVE_TICK))
            .await;
        self.commits.mark_unchanged();
        self.clock.advance(DRAFT_SAVE_TICK).unwrap();
        self.commits.changed().await.expect("draft committed");
    }
}

struct Stream {
    owner: Arc<SessionOwnerAddress>,
    input: OwnerInput,
    result: oneshot::Receiver<OwnedSettlement>,
    key: SessionLogKey,
    reader: RecordedReader,
    live: SessionLiveCut,
    published: Vec<StoredSessionLogEvent>,
}

impl Stream {
    async fn start(
        setup: &mut ScriptedSession,
        log: &SessionLogWriter,
        mut reader: RecordedReader,
    ) -> Self {
        let owner = setup.owner();
        let (input, caller) = setup.start_watcher_turn(&owner).await;
        assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
        setup
            .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
            .await;
        while !matches!(reader.next_event().await, SessionEvent::TurnStarted { .. }) {}
        let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
        let key = session_log_input(&board).session_key;
        let live = log.capture_head_and_subscribe(&key).await.unwrap().unwrap();
        Self {
            owner,
            input,
            result: caller.terminal,
            key,
            reader,
            live,
            published: Vec::new(),
        }
    }

    async fn send(&self, setup: &ScriptedSession, fact: SessionLifecycleFact) {
        let incarnation = self.owner.snapshots().borrow().owner.incarnation;
        setup
            .script
            .run_events(incarnation)
            .unwrap()
            .send(fact)
            .await
            .unwrap();
        self.owner.drain_events_for_test().await;
    }

    async fn write(&self, setup: &ScriptedSession, text: &str) {
        let item = TypedItemFact::Drafted {
            correlation: ItemCorrelation {
                family: ItemFamily::AgentMessage,
                source_key: SourceItemKey::AgentNamed("streaming-answer".into()),
            },
            body: DraftItemBody::Assistant(AssistantBody::Message {
                text: BoundedText::whole(text),
            }),
        };
        self.send(
            setup,
            SessionLifecycleFact::StreamFlush {
                run: self.input.generation,
                turn: StreamTurn::Observed(Some(self.input.turn)),
                observations: vec![SessionObservation::Item(item)],
            },
        )
        .await;
    }

    async fn expect_text(&mut self, prefix: &str, suffix: &str) -> ItemId {
        if prefix.is_empty() {
            let SessionLiveChange::Saved(opened) = self.live.changes.recv().await.unwrap() else {
                panic!("text preceded its opening");
            };
            assert!(matches!(
                opened.record.payload,
                SessionLogEventPayload::ItemOpened { .. }
            ));
            self.published.push(*opened);
            assert!(matches!(
                self.live.changes.recv().await.unwrap(),
                SessionLiveChange::PartRevision {
                    part_revision: 1,
                    kind: LivePartKind::Text,
                    ..
                }
            ));
        }
        let SessionLiveChange::TextAdded(addition) = self.live.changes.recv().await.unwrap() else {
            panic!("expected one addition at the exact byte offset");
        };
        assert_eq!(addition.part_revision, 1);
        assert_eq!(usize::try_from(addition.from_byte).unwrap(), prefix.len());
        assert_eq!(addition.text, suffix);
        addition.item_id
    }

    async fn check_saved(&self, log: &SessionLogWriter, item: &ItemId, expected: &str) {
        let joined = log
            .capture_head_and_subscribe(&self.key)
            .await
            .unwrap()
            .unwrap();
        let part = joined
            .open_parts
            .iter()
            .find(|part| &part.item_id == item)
            .unwrap();
        assert_eq!(part.text, expected);
        let drafts = log.draft_texts(&self.key, item).await.unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].text, part.text);
    }

    async fn finish(
        &mut self,
        setup: &ScriptedSession,
        log: &SessionLogWriter,
        id: &ItemId,
        expected: &str,
    ) {
        while !matches!(
            self.reader.next_event().await,
            SessionEvent::TurnEnded { .. }
        ) {}
        script::assert_prompt_end(&self.input, (&mut self.result).await.unwrap());
        let mut closed = false;
        loop {
            match self.live.changes.recv().await.unwrap() {
                SessionLiveChange::Saved(event) => {
                    let ended = matches!(
                        event.record.payload,
                        SessionLogEventPayload::TurnEnded { .. }
                    );
                    self.published.push(*event);
                    if ended {
                        break;
                    }
                }
                SessionLiveChange::PartClosed { item_id, .. } => {
                    assert_eq!(&item_id, id);
                    assert_eq!(
                        self.published.last().unwrap().record.payload.kind(),
                        "itemFinished"
                    );
                    assert!(!closed);
                    closed = true;
                }
                other => panic!("unexpected change at finish {other:?}"),
            }
        }
        assert!(closed);
        let cut = log
            .durable_cut(&self.key, self.live.durable_head)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(self.published, cut.events);
        assert_eq!(self.live.changes.try_recv(), Err(TryRecvError::Empty));
        let kinds: Vec<_> = cut
            .events
            .iter()
            .map(|row| row.record.payload.kind())
            .collect();
        assert_eq!(
            kinds,
            ["itemOpened", "itemFinished", "itemFinished", "turnEnded"]
        );
        let mut texts = Vec::new();
        for event in &cut.events {
            if let SessionLogEventPayload::ItemFinished { item } = &event.record.payload {
                let ItemBody::Assistant {
                    body: AssistantBody::Message { text },
                    ..
                } = &item.body
                else {
                    panic!("expected message")
                };
                assert!(
                    log.draft_texts(&self.key, &item.id)
                        .await
                        .unwrap()
                        .is_empty()
                );
                texts.push(text.text());
            }
        }
        assert_eq!(texts, ["answer-0", expected]);
        assert_eq!(self.owner.save_status_for_test().lost, 0);
        assert!(Arc::ptr_eq(&setup.owner(), &self.owner));
    }

    async fn check_next_prompt(&mut self, setup: &mut ScriptedSession) {
        let (next, caller) = setup.start_watcher_turn(&self.owner).await;
        assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
        setup
            .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
            .await;
        let incarnation = self.owner.snapshots().borrow().owner.incarnation;
        assert_eq!(
            setup.script.finish_prompt(incarnation).unwrap().input_id,
            next.input
        );
        script::assert_prompt_end(&next, caller.terminal.await.unwrap());
        while !matches!(
            self.reader.next_event().await,
            SessionEvent::TurnEnded { .. }
        ) {}
        assert!(Arc::ptr_eq(&setup.owner(), &self.owner));
        assert_eq!(self.owner.save_status_for_test().lost, 0);
    }
}

// Replace before this owner's first prompt so the new turn belongs wholly to
// the replacement. The previous opening landed but the receipt was unreadable.
async fn replace_pending(setup: &ScriptedSession, log: &SessionLogWriter, disk: &SlowDisk) {
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let session = session_log_input(&board);
    log.ensure_session(&session).await.unwrap();
    let key = session.session_key;
    let mut old = log.capture_head_and_subscribe(&key).await.unwrap().unwrap();
    let item = Item {
        id: "superseded".parse().unwrap(),
        turn: None,
        order: 1.into(),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).unwrap(),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group".parse().unwrap(),
                order: 1.into(),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(""),
            },
        },
    };
    let part = "text".parse().unwrap();
    log.begin_live_part(&key, &item.id, &part, LivePartKind::Text, 1)
        .unwrap();
    log.append_live_text(
        &key,
        LiveTextAddition {
            item_id: item.id.clone(),
            part_id: part,
            part_revision: 1,
            from_byte: 0,
            text: "old".into(),
        },
    )
    .unwrap();
    disk.lose.store(true, Ordering::SeqCst);
    let open = log.new_event(SessionLogEventPayload::ItemOpened { item: item.clone() });
    let answer = log
        .commit_events(key.clone(), None, vec![open.clone()])
        .await;
    assert!(matches!(answer, Err(SessionLogCommitFailure::NotSaved(_))));
    let saved = log
        .events_after(&old.history_id, old.durable_head, 1)
        .await
        .unwrap();
    assert_eq!(saved[0].event_id, open.event_id);
    assert_eq!(old.changes.try_recv(), Err(TryRecvError::Empty));
    let history_id = log.replace_history(&key, false).await.unwrap();
    assert_eq!(
        old.changes.recv().await.unwrap(),
        SessionLiveChange::HistoryReplaced {
            history_id: history_id.clone()
        }
    );
    let fresh = log.capture_head_and_subscribe(&key).await.unwrap().unwrap();
    assert_eq!(fresh.history_id, history_id);
    assert!(fresh.open_parts.is_empty());
    assert_eq!(old.changes.try_recv(), Err(TryRecvError::Empty));
    assert!(log.draft_texts(&key, &item.id).await.unwrap().is_empty());
}

async fn exercise_stream(
    stream: &mut Stream,
    setup: &ScriptedSession,
    log: &SessionLogWriter,
    disk: &mut SlowDisk,
    lose: bool,
    pace: Duration,
) -> ItemId {
    disk.commits.mark_unchanged();
    disk.lose.store(lose, Ordering::SeqCst);
    stream.write(setup, "first").await;
    if lose {
        disk.commits.changed().await.unwrap();
        let retry = disk
            .clock
            .monotonic_now()
            .after(BUSY_RECOVERY_PROBE_INTERVAL);
        disk.clock.not_due_check_now(retry).await;
        assert!(!disk.lose.load(Ordering::SeqCst));
        assert_eq!(stream.live.changes.try_recv(), Err(TryRecvError::Empty));
        let saved = log
            .events_after(&stream.live.history_id, stream.live.durable_head, 1)
            .await
            .unwrap();
        let SessionLogEventPayload::ItemOpened { item } = &saved[0].record.payload else {
            panic!("opening missing")
        };
        assert!(
            log.draft_texts(&stream.key, &item.id)
                .await
                .unwrap()
                .is_empty()
        );
        disk.clock.advance(BUSY_RECOVERY_PROBE_INTERVAL).unwrap();
    }
    let id = stream.expect_text("", "first").await;
    disk.close_window().await;
    stream.check_saved(log, &id, "first").await;

    stream.send(setup, answer_item(&stream.input, 0)).await;
    let SessionLiveChange::Saved(intermediate) = stream.live.changes.recv().await.unwrap() else {
        panic!("missing intermediate item")
    };
    stream.published.push(*intermediate);
    disk.clock.advance(pace).unwrap();
    stream.write(setup, "first café").await;
    assert_eq!(stream.expect_text("first", " café").await, id);
    disk.close_window().await;
    stream.check_saved(log, &id, "first café").await;
    id
}

async fn run_round(stall: Duration, pace: Duration, order: &[usize], replace: bool) -> usize {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let folder = tempfile::tempdir().unwrap();
    let path = folder
        .path()
        .join(switchboard_session_events::SESSION_LOG_FILE_NAME);
    let (mut disk, store) = SlowDisk::open(clock.clone(), &path, stall).await;
    let (log, task) = SessionLogWriter::with_store(store, clock.clone(), Default::default());
    log.run_startup_recovery().await.unwrap();
    let stop = CancellationToken::new();
    let guard = stop.clone().drop_guard();
    let writer = tokio::task::spawn_blocking(move || {
        tokio::runtime::Handle::current().block_on(task.run(stop));
    });
    let mut sessions = Vec::new();
    let mut readers = Vec::new();
    for _ in order {
        let fixture = StoreFixture::new(clock.clone()).await;
        let target = fixture.record_session(SCRIPTED_SESSION).await;
        let setup = start_recorded_session(
            fixture,
            target,
            &log,
            ScriptControls {
                work: ScriptedWork::HoldPromptReply,
                ..Default::default()
            },
        )
        .await;
        readers.push(attach_after_load(&setup).await);
        sessions.push(setup);
    }
    let journal = log.attach_draft_journal(DraftLayoutRollout::ReplaceThenAppend);
    let draft_stop = CancellationToken::new();
    let drafts = tokio::spawn(journal.run(draft_stop.clone()));
    let first = order[0];
    if replace {
        let original = sessions[first].owner();
        replace_pending(&sessions[first], &log, &disk).await;
        assert!(Arc::ptr_eq(&sessions[first].owner(), &original));
    }
    let mut streams = Vec::new();
    for (setup, reader) in sessions.iter_mut().zip(readers) {
        streams.push(Stream::start(setup, &log, reader).await);
    }
    let mut ids = BTreeMap::new();
    for &index in order {
        let id = exercise_stream(
            &mut streams[index],
            &sessions[index],
            &log,
            &mut disk,
            !replace && index == first,
            pace,
        )
        .await;
        ids.insert(index, id);
    }
    for &index in order {
        let stream = &mut streams[index];
        stream.write(&sessions[index], "first café!").await;
        assert_eq!(stream.expect_text("first café", "!").await, ids[&index]);
    }
    clock
        .not_due_check_now(clock.monotonic_now().after(DRAFT_SAVE_TICK))
        .await;
    let (entered, blocked) = oneshot::channel();
    *disk.hold.lock().unwrap() = Some(entered);
    clock.advance(DRAFT_SAVE_TICK).unwrap();
    let release = blocked.await.expect("draft save held before commit");
    let mut ended_inside = 0;
    for &index in order.iter().rev() {
        let stream = &streams[index];
        let incarnation = stream.owner.snapshots().borrow().owner.incarnation;
        let answer = sessions[index].script.finish_prompt(incarnation).unwrap();
        assert_eq!(answer.input_id, stream.input.input);
        stream.owner.drain_events_for_test().await;
        ended_inside += 1;
    }
    release.send(()).unwrap();
    for (index, (stream, setup)) in streams.iter_mut().zip(&sessions).enumerate() {
        stream
            .finish(setup, &log, &ids[&index], "first café!")
            .await;
    }
    for (stream, setup) in streams.iter_mut().zip(&mut sessions) {
        stream.check_next_prompt(setup).await;
    }
    for setup in &sessions {
        setup.door.shutdown().await;
    }
    draft_stop.cancel();
    drafts.await.unwrap();
    drop(guard);
    writer.await.unwrap();
    ended_inside
}

#[test]
fn sessions_survive_slow_saves_while_text_streams() {
    use hegel::generators as gs;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut overlaps = [0; 2];
    hegel::Hegel::new(|case| {
        let stall =
            Duration::from_secs(case.draw(gs::integers::<u64>().min_value(1).max_value(11)));
        let pace =
            Duration::from_millis(case.draw(gs::integers::<u64>().min_value(1).max_value(99)));
        let mut order = [0, 1, 2];
        for end in [2, 1] {
            order.swap(end, case.draw(gs::integers::<usize>().max_value(end)));
        }
        for replace in [false, true] {
            let ends = runtime.block_on(run_round(stall, pace, &order, replace));
            assert_eq!(ends, 3);
            overlaps[usize::from(replace)] += 1;
        }
    })
    .settings(hegel::Settings::new().test_cases(12).seed(Some(0x674)))
    .run();
    eprintln!("rounds ending during draft commit, retry and replacement {overlaps:?}");
    assert!(overlaps.into_iter().all(|count| count > 0));
}
