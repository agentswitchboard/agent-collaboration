//! Review R1 regression proofs for DEL-12 (B1–B3):
//! - B1: a later batch waits for an earlier saving batch's commit or rollback before staging.
//! - B2: refused/failed saving batches leak zero live text into `SessionLogLive`.
//! - B3: projection replacement preserves agent item ownership so turn loss still interrupts.

use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};

use message_board::SessionRef;
use router_clock::RuntimeClock;
use session_event_model::{
    DraftItemBody, ItemCorrelation, ItemFamily, SessionEvent, SourceItemKey, StopReason,
    TurnOutcome, TypedItemFact,
};
use switchboard_session_log::{
    SessionLogEventPayload, SessionLogFaultPoint, SessionLogKey, SessionLogStore,
};
use switchboard_session_payloads::{AssistantBody, BoundedText};

use tokio_util::sync::CancellationToken;

use super::{baseline, ended, fixed_v7, fixture, log_key, publisher, stamp, started};
use crate::{
    DurablePublicationOutcome, DurablePublisher, ProviderSessionEventHub, RecordingBudget,
    SessionLiveChange, SessionLogWriter,
    owner_inbox::{
        HubHistoryAvailability, HubPublicationBaseline, HubPublicationFact, HubPublicationStamp,
    },
    session_log_key,
};

type FaultGate = (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);

pub(super) fn named(family: ItemFamily, name: &str) -> ItemCorrelation {
    ItemCorrelation {
        family,
        source_key: SourceItemKey::AgentNamed(name.to_owned()),
    }
}

pub(super) fn drafted(correlation: &ItemCorrelation, body: DraftItemBody) -> HubPublicationFact {
    HubPublicationFact::Item(TypedItemFact::Drafted {
        correlation: correlation.clone(),
        body,
    })
}

pub(super) fn completed(correlation: &ItemCorrelation) -> HubPublicationFact {
    HubPublicationFact::Item(TypedItemFact::Completed {
        correlation: correlation.clone(),
    })
}

pub(super) fn reply(text: &str) -> DraftItemBody {
    DraftItemBody::Assistant(AssistantBody::Message {
        text: BoundedText::whole(text),
    })
}

pub(super) fn finished(turn: &str) -> HubPublicationFact {
    HubPublicationFact::Event(SessionEvent::TurnEnded {
        turn_id: turn.to_owned(),
        outcome: TurnOutcome::Ended {
            stop_reason: StopReason::EndTurn,
            local_cause: None,
        },
    })
}

pub(super) async fn saved_payload_kinds(
    writer: &SessionLogWriter,
    key: &SessionLogKey,
) -> Vec<&'static str> {
    let Some(head) = writer.head(key).await.expect("head") else {
        return Vec::new();
    };
    writer
        .events_after(&head.history_id, 0, 100)
        .await
        .expect("events")
        .into_iter()
        .map(|event| event.record.payload.kind())
        .collect()
}

pub(super) async fn saved_item_events(
    writer: &SessionLogWriter,
    key: &SessionLogKey,
) -> Vec<(&'static str, String, u64)> {
    let Some(head) = writer.head(key).await.expect("head") else {
        return Vec::new();
    };
    writer
        .events_after(&head.history_id, 0, 100)
        .await
        .expect("events")
        .into_iter()
        .filter_map(|event| match event.record.payload {
            SessionLogEventPayload::ItemOpened { item } => Some(("opened", item)),
            SessionLogEventPayload::ItemFinished { item } => Some(("finished", item)),
            SessionLogEventPayload::ItemCorrected { item } => Some(("corrected", item)),
            SessionLogEventPayload::ItemInterrupted { item } => Some(("interrupted", item)),
            _ => None,
        })
        .map(|(kind, item)| (kind, item.id.as_str().to_owned(), item.order.get()))
        .collect()
}

async fn wait_gate_entered(entered: std::sync::mpsc::Receiver<()>) {
    tokio::task::spawn_blocking(move || entered.recv())
        .await
        .expect("join")
        .expect("fault gate entered");
}

/// B1: Batch B (`TurnEnded`) spawned while Batch A (`Completed` + invalid turn end) is still
/// uncommitted MUST wait for Batch A to fail and revert `log_record`, so Batch B sees the reply
/// still open, closes it before `TurnEnded`, and leaves SQLite and live parts closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b1_batch_behind_failed_save_waits_for_rollback_and_closes_open_reply() {
    let clock: Arc<dyn RuntimeClock> =
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let gate: Arc<Mutex<Option<FaultGate>>> = Arc::new(Mutex::new(None));
    let probe_gate = Arc::clone(&gate);
    let root = tempfile::tempdir().expect("session log directory");
    let log_store = SessionLogStore::open(
        &root
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
    )
    .await
    .expect("session log")
    .with_probe(Box::new(move |point| {
        if point == SessionLogFaultPoint::GroupBegun
            && let Some((entered, release)) = probe_gate.lock().expect("gate").take()
        {
            let _ = entered.send(());
            let _ = release.recv();
        }
    }));
    let (writer, writer_task) =
        SessionLogWriter::with_store(log_store, Arc::clone(&clock), RecordingBudget::default());
    writer.run_startup_recovery().await.expect("repair");
    let stop = CancellationToken::new();
    tokio::spawn(writer_task.run(stop.clone()));
    let hub = Arc::new(
        ProviderSessionEventHub::new(
            clock,
            Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
        )
        .with_session_log(Arc::clone(&writer)),
    );
    let session: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": fixed_v7(1), "endpointId": "claude-local"},
        "sessionId": fixed_v7(2),
    }))
    .expect("session");
    let (inbox, inbox_task) = hub.owner_inbox(session.clone(), NonZeroUsize::new(8).expect("cap"));
    let incarnation = fixed_v7(3);
    inbox.install_incarnation(None, incarnation).expect("owner");
    tokio::spawn(inbox_task.expect("inbox").run(stop.clone()));
    let key = session_log_key(&session);
    let pub_handle = DurablePublisher::for_hub_session(&hub, &session, inbox);
    let mk_stamp = |sequence| HubPublicationStamp {
        incarnation,
        sequence,
    };

    assert_eq!(
        pub_handle.publish_rebase(mk_stamp(1), baseline()).await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        pub_handle
            .publish_commit(mk_stamp(2), vec![started("turn-1")], 0)
            .await,
        DurablePublicationOutcome::Shown
    );
    let message = named(ItemFamily::AgentMessage, "msg-b1");
    assert_eq!(
        pub_handle
            .publish_commit(mk_stamp(3), vec![drafted(&message, reply("partial"))], 0)
            .await,
        DurablePublicationOutcome::Shown
    );

    // Pause Batch A inside the writer before its refusal lands, then launch Batch B behind it.
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *gate.lock().expect("gate") = Some((entered_tx, release_rx));

    let batch_a = tokio::spawn(pub_handle.publish_commit(
        mk_stamp(4),
        vec![completed(&message), finished("wrong-turn")],
        0,
    ));
    wait_gate_entered(entered_rx).await;

    let batch_b = tokio::spawn(pub_handle.publish_commit(mk_stamp(5), vec![finished("turn-1")], 0));
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert!(
        !batch_b.is_finished(),
        "Batch B must wait for Batch A's commit/rollback before staging"
    );

    release_tx.send(()).expect("release Batch A");
    let outcome_a = batch_a.await.expect("join A");
    let outcome_b = batch_b.await.expect("join B");

    assert!(
        matches!(outcome_a, DurablePublicationOutcome::NotShown),
        "Batch A was refused by SQLite: {outcome_a:?}"
    );
    // Batch B's stamp (5) is out-of-sequence at the inbox because stamp 4 was refused,
    // so its outcome is NotShown — yet its SQLite commit succeeded AFTER Batch A's rollback
    // and closed the still-open reply before TurnEnded.
    assert_eq!(outcome_b, DurablePublicationOutcome::NotShown);
    assert_eq!(pub_handle.saves().status().lost, 1);
    assert_eq!(
        saved_payload_kinds(&writer, &key).await,
        ["turnStarted", "itemOpened", "itemFinished", "turnEnded"],
        "Batch B saw the rolled-back open reply and closed it before TurnEnded"
    );
    let cut = writer
        .capture_head_and_subscribe(&key)
        .await
        .expect("cut")
        .expect("log exists");
    assert!(
        cut.open_parts.is_empty(),
        "live parts are closed once Batch B finishes the reply: {:?}",
        cut.open_parts
    );
    stop.cancel();
}

/// B2 (case 1): refusing a named draft ("old") leaks zero live text into `SessionLogLive`, so a
/// subsequent successful opening of the same correlation ("new") reveals only "new".
#[tokio::test]
async fn b2_refused_opening_leaks_no_live_text_and_retry_shows_only_new_text() {
    let fixture = fixture(8).await;
    let pub_handle = publisher(&fixture);
    let message = named(ItemFamily::AgentMessage, "msg-b2-open");
    pub_handle
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    assert_eq!(
        pub_handle
            .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
            .await,
        DurablePublicationOutcome::Shown
    );
    let mut live = fixture
        .writer
        .capture_head_and_subscribe(&log_key())
        .await
        .expect("subscribe")
        .expect("log");

    let refused = pub_handle
        .publish_commit(
            stamp(&fixture, 3),
            vec![drafted(&message, reply("old")), finished("wrong-turn")],
            0,
        )
        .await;
    assert_eq!(refused, DurablePublicationOutcome::NotShown);
    assert_eq!(pub_handle.saves().status().lost, 1);
    assert!(
        live.changes.try_recv().is_err(),
        "already-subscribed live receiver saw zero bytes from the refused opening"
    );
    let after_refusal = fixture
        .writer
        .capture_head_and_subscribe(&log_key())
        .await
        .expect("cut")
        .expect("log");
    assert!(
        after_refusal.open_parts.is_empty(),
        "no stale live part survived in SessionLogLive: {:?}",
        after_refusal.open_parts
    );

    // Even after a replacing rebase (as the owner performs after a log refusal), the agent-named
    // correlation keeps its ID; opening it with "new" reveals ONLY "new", never "old".
    assert_eq!(
        pub_handle
            .publish_rebase(
                stamp(&fixture, 4),
                HubPublicationBaseline {
                    turn_running: true,
                    history: HubHistoryAvailability::Unavailable,
                    ..baseline()
                },
            )
            .await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        pub_handle
            .publish_commit(stamp(&fixture, 5), vec![drafted(&message, reply("new"))], 0)
            .await,
        DurablePublicationOutcome::Shown
    );
    let mut texts = Vec::new();
    while let Ok(change) = live.changes.try_recv() {
        if let SessionLiveChange::TextAdded(addition) = change {
            texts.push((addition.part_revision, addition.from_byte, addition.text));
        }
    }
    assert_eq!(texts, [(1, 0, "new".to_owned())]);
    let after_retry = fixture
        .writer
        .capture_head_and_subscribe(&log_key())
        .await
        .expect("cut")
        .expect("log");
    assert_eq!(after_retry.open_parts.len(), 1);
    assert_eq!(after_retry.open_parts[0].part_revision, 1);
    assert_eq!(after_retry.open_parts[0].text, "new");
}

/// B2 (case 2): a failed saving batch that also updates an already-open part leaks zero bytes to
/// live readers, and a subsequent update appends cleanly from the prior committed offset.
#[tokio::test]
async fn b2_failed_saving_batch_with_open_part_update_leaks_no_live_text() {
    let fixture = fixture(8).await;
    let pub_handle = publisher(&fixture);
    let message = named(ItemFamily::AgentMessage, "msg-b2-update");
    pub_handle
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    assert_eq!(
        pub_handle
            .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
            .await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        pub_handle
            .publish_commit(stamp(&fixture, 3), vec![drafted(&message, reply("Hel"))], 0)
            .await,
        DurablePublicationOutcome::Shown
    );
    let mut live = fixture
        .writer
        .capture_head_and_subscribe(&log_key())
        .await
        .expect("subscribe")
        .expect("log");
    assert_eq!(live.open_parts.len(), 1);
    assert_eq!(live.open_parts[0].text, "Hel");

    // Batch carries an open-part update ("Hello") AND an invalid turn end so its save fails.
    let refused = pub_handle
        .publish_commit(
            stamp(&fixture, 4),
            vec![drafted(&message, reply("Hello")), finished("wrong-turn")],
            0,
        )
        .await;
    assert_eq!(refused, DurablePublicationOutcome::NotShown);
    assert_eq!(pub_handle.saves().status().lost, 1);
    assert!(
        live.changes.try_recv().is_err(),
        "failed saving batch must not broadcast open-part bytes"
    );
    let after_refusal = fixture
        .writer
        .capture_head_and_subscribe(&log_key())
        .await
        .expect("cut")
        .expect("log");
    assert_eq!(after_refusal.open_parts[0].text, "Hel");

    // Pure streaming retry (reusing the unapplied stamp 4 after refusal) continues cleanly
    // from byte offset 3 because the failed batch leaked zero bytes and rolled back its cursor.
    assert_eq!(
        pub_handle
            .publish_commit(
                stamp(&fixture, 4),
                vec![drafted(&message, reply("Hello world"))],
                0,
            )
            .await,
        DurablePublicationOutcome::Shown
    );
    let mut added = Vec::new();
    while let Ok(change) = live.changes.try_recv() {
        if let SessionLiveChange::TextAdded(addition) = change {
            added.push((addition.part_revision, addition.from_byte, addition.text));
        }
    }
    assert_eq!(added, [(1, 3, "lo world".to_owned())]);
}

#[tokio::test]
async fn a_finished_tool_keeps_its_place_across_a_replacing_rebase() {
    use switchboard_session_payloads::{ItemBody, ToolAction, ToolCall, ToolKind, ToolState};

    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    let key = log_key();
    let tool = named(ItemFamily::ToolCall, "tool");
    let message = named(ItemFamily::AgentMessage, "following");
    let result = |text: &str| AssistantBody::ToolCall {
        call: Box::new(ToolCall {
            source_name: None,
            kind: ToolKind::Execute,
            title: None,
            action: ToolAction::NotReported,
            state: ToolState::Completed {
                output: Some(BoundedText::whole(text)),
                exit_code: Some(0),
            },
            locations: Vec::new(),
            omitted_locations: None,
        }),
    };
    let report = |text: &str| drafted(&tool, DraftItemBody::Assistant(result(text)));
    let commit = |sequence, facts| publisher.publish_commit(stamp(&fixture, sequence), facts, 0);
    assert_eq!(
        publisher
            .publish_rebase(stamp(&fixture, 1), baseline())
            .await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        commit(2, vec![started("turn-1")]).await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        commit(3, vec![report("first"), completed(&tool)]).await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        commit(4, vec![drafted(&message, reply("after"))]).await,
        DurablePublicationOutcome::Shown
    );
    let before = fixture.writer.durable_cut(&key, 0).await.unwrap().unwrap();
    let [_, finished, following] = before.events.as_slice() else {
        panic!("expected a turn, a finished call and an open message")
    };
    let SessionLogEventPayload::ItemFinished { item } = &finished.record.payload else {
        panic!("call did not finish")
    };
    let SessionLogEventPayload::ItemOpened { item: next } = &following.record.payload else {
        panic!("message did not open")
    };
    assert!(item.order.get() < next.order.get());
    let mut expected = item.clone();
    let ItemBody::Assistant { body, .. } = &mut expected.body else {
        panic!("expected an assistant tool")
    };
    assert_eq!(*body, result("first"));
    *body = result("corrected");

    assert_eq!(
        publisher
            .publish_rebase(
                stamp(&fixture, 5),
                HubPublicationBaseline {
                    turn_running: true,
                    history: HubHistoryAvailability::Unavailable,
                    ..baseline()
                }
            )
            .await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        commit(6, vec![report("first")]).await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        fixture.writer.durable_cut(&key, 0).await.unwrap().unwrap(),
        before
    );

    assert_eq!(
        commit(7, vec![report("corrected")]).await,
        DurablePublicationOutcome::Shown
    );
    let after = fixture.writer.durable_cut(&key, 0).await.unwrap().unwrap();
    let (correction, prefix) = after.events.split_last().unwrap();
    assert_eq!(prefix, before.events.as_slice());
    assert_eq!(
        correction.record.payload,
        SessionLogEventPayload::ItemCorrected { item: expected }
    );
    let live = fixture
        .writer
        .capture_head_and_subscribe(&key)
        .await
        .unwrap()
        .unwrap();
    let [part] = live.open_parts.as_slice() else {
        panic!("expected only the following message")
    };
    assert_eq!(part.item_id, next.id);
    assert_eq!(part.text, "after");
}

/// B3: replacing the projection during a turn (`HistoryUnavailable` rebase clears `typed.items`)
/// preserves agent item ownership in `log_record`, so losing the turn still saves `ItemInterrupted`
/// once before `TurnEnded` and closes the live part.
#[tokio::test]
async fn b3_replacing_projection_during_turn_still_interrupts_open_agent_item_on_loss() {
    let fixture = fixture(8).await;
    let pub_handle = publisher(&fixture);
    let message = named(ItemFamily::AgentMessage, "msg-b3");
    pub_handle
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    assert_eq!(
        pub_handle
            .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
            .await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        pub_handle
            .publish_commit(
                stamp(&fixture, 3),
                vec![drafted(&message, reply("partial"))],
                0,
            )
            .await,
        DurablePublicationOutcome::Shown
    );
    let opened = saved_item_events(&fixture.writer, &log_key()).await;
    let [(_, opened_id, opened_place)] = opened.as_slice() else {
        panic!("expected one opened item: {opened:?}");
    };
    let (opened_id, opened_place) = (opened_id.clone(), *opened_place);

    // Replacing rebase wipes `typed.items` while turn-1 is still active.
    assert_eq!(
        pub_handle
            .publish_rebase(
                stamp(&fixture, 4),
                HubPublicationBaseline {
                    turn_running: true,
                    history: HubHistoryAvailability::Unavailable,
                    ..baseline()
                },
            )
            .await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        pub_handle
            .publish_commit(stamp(&fixture, 5), vec![ended("turn-1")], 0)
            .await,
        DurablePublicationOutcome::Shown
    );

    assert_eq!(
        saved_payload_kinds(&fixture.writer, &log_key()).await,
        ["turnStarted", "itemOpened", "itemInterrupted", "turnEnded"]
    );
    assert_eq!(
        saved_item_events(&fixture.writer, &log_key()).await,
        [
            ("opened", opened_id.clone(), opened_place),
            ("interrupted", opened_id, opened_place),
        ]
    );
    let cut = fixture
        .writer
        .capture_head_and_subscribe(&log_key())
        .await
        .expect("cut")
        .expect("log");
    assert!(
        cut.open_parts.is_empty(),
        "interrupted item must disappear from open_parts: {:?}",
        cut.open_parts
    );
}
