use std::{
    collections::{BTreeMap, BTreeSet},
    pin::pin,
    sync::Arc,
};

use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, CommandEvent, CommandReceipt, PromptVerb, QueuePauseReason,
    QueuedAuthority, ReceiptAction, SessionLogEventPayload, SessionLogKey, WaitingList,
    WaitingState,
};
use switchboard_session_payloads::{FirstSeenAtMs, Item, ItemBody, SessionBody};
use tokio::sync::Barrier;
use tokio_util::sync::CancellationToken;

use super::{manual_clock, open, session_input};
use crate::SessionLogWriter;

const FIRST: &str = "019f0000-0000-7000-8000-000000000101";
const SECOND: &str = "019f0000-0000-7000-8000-000000000102";

fn queue_prompt(order: u32) -> CommandEvent {
    let authority = QueuedAuthority {
        person_id: "019f0000-0000-7000-8000-0000000000aa"
            .parse()
            .expect("sender"),
        ticket: None,
        workspaces: Vec::new(),
    };
    CommandEvent::Queued {
        receipt: CommandReceipt {
            sender: authority.person_id.clone(),
            content_sha256: "0".repeat(64).parse().expect("digest"),
            action: ReceiptAction::Prompt {
                prompt: AdmittedPrompt {
                    verb: PromptVerb::Queue,
                    parts: vec![AdmittedPart::Text {
                        text: format!("prompt {order}"),
                    }],
                    model: None,
                    mode: None,
                    display_alias: Some(format!("row {order}")),
                    sender_sequence: None,
                    expires_at_ms: u64::MAX,
                },
            },
        },
        queue_order: order,
        state: WaitingState::Queued,
        authority,
    }
}

fn claim_prompt() -> CommandEvent {
    CommandEvent::Claimed {
        turn_id: None,
        admission_id: "claim".into(),
    }
}

fn notice(place: u64) -> SessionLogEventPayload {
    SessionLogEventPayload::ItemFinished {
        item: Item {
            id: format!("notice-{place}").parse().expect("item"),
            turn: None,
            order: place.into(),
            first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
            body: ItemBody::Session {
                body: SessionBody::Notice {
                    text: format!("notice {place}"),
                },
            },
        },
    }
}

// Build the expected list from the inputs and confirmed numbers, without reading the index.
async fn save_queue_change(
    writer: &SessionLogWriter,
    key: &SessionLogKey,
    expected: &mut WaitingList,
    request: &str,
    command: &CommandEvent,
    item_place: Option<u64>,
) -> u64 {
    let mut events = Vec::new();
    if let Some(place) = item_place {
        events.push(writer.new_event(notice(place)));
    }
    events.push(writer.new_command_event(
        request,
        SessionLogEventPayload::Command {
            command: command.clone(),
        },
    ));
    let number = writer
        .commit_events(key.clone(), None, events)
        .await
        .expect("save queue change")
        .durable_end()
        .expect("saved event");
    expected.apply(request, number, command);
    number
}

#[tokio::test]
async fn concurrent_captures_match_the_queue_at_their_own_committed_event() {
    let folder = tempfile::tempdir().expect("temp folder");
    let (writer, task) = open(folder.path(), manual_clock()).await;
    writer.run_startup_recovery().await.expect("repair");
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));
    let session = session_input("race");
    let head = writer.ensure_session(&session).await.expect("session");
    let key = session.session_key;
    let changes = [
        (FIRST, queue_prompt(1), None),
        (SECOND, queue_prompt(2), Some(7)),
        (
            "",
            CommandEvent::QueuePaused {
                reason: QueuePauseReason::UserInterrupt,
            },
            None,
        ),
        (FIRST, CommandEvent::QueueResumed, Some(42)),
        (FIRST, claim_prompt(), None),
        (SECOND, claim_prompt(), None),
    ];

    // Race both readers against each commit. The next save cannot start until both
    // captures finish, but either side of this round's commit is valid.
    let start = Arc::new(Barrier::new(3));
    let rounds = changes.len();
    let start_reader = || {
        let (writer, key, start) = (Arc::clone(&writer), key.clone(), Arc::clone(&start));
        tokio::spawn(async move {
            let mut positions = Vec::new();
            for _ in 0..rounds {
                start.wait().await;
                positions.push(
                    writer
                        .capture_position(&key)
                        .await
                        .expect("capture")
                        .expect("log"),
                );
            }
            positions
        })
    };
    let first = start_reader();
    let second = start_reader();
    let saves = tokio::spawn(async move {
        let mut expected = WaitingList::default();
        let mut last_place = 0;
        let mut record = BTreeMap::from([(0, (last_place, expected.entries()))]);
        for (request, command, item_place) in changes {
            start.wait().await;
            let number =
                save_queue_change(&writer, &key, &mut expected, request, &command, item_place)
                    .await;
            last_place = item_place.unwrap_or(last_place);
            // Only the end of a forced group is visible, never the item alone.
            assert!(
                record
                    .insert(number, (last_place, expected.entries()))
                    .is_none()
            );
        }
        record
    });
    let (record, first, second) = tokio::try_join!(saves, first, second).expect("queue tasks");
    stop.cancel();
    running.await.expect("writer stopped");

    let ends: Vec<_> = record.keys().copied().collect();
    assert_eq!(ends, [0, 1, 3, 4, 6, 7, 8]);
    for captures in [first, second] {
        let mut observed = BTreeSet::new();
        assert_eq!(captures.len(), rounds);
        for (allowed, position) in ends.windows(2).zip(captures) {
            let number = position.cut.event_number;
            assert_eq!(position.history_id, head.history_id);
            assert!(
                allowed.contains(&number),
                "event {number} outside {allowed:?}"
            );
            let (place, queue) = record.get(&number).expect("committed event");
            assert_eq!(position.cut.last_item_place, *place, "event {number}");
            assert_eq!(&position.waiting, queue, "event {number}");
            observed.insert(number);
        }
        assert!(observed.len() > 1, "only saw {observed:?}");
    }
}

#[tokio::test]
async fn a_claim_between_head_and_waiting_reads_breaks_the_pair_but_not_a_capture() {
    let folder = tempfile::tempdir().expect("temp folder");
    let (writer, task) = open(folder.path(), manual_clock()).await;
    writer.run_startup_recovery().await.expect("repair");
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));
    let session = session_input("split");
    writer.ensure_session(&session).await.expect("session");
    let key = &session.session_key;
    let mut expected = WaitingList::default();
    let queued =
        save_queue_change(&writer, key, &mut expected, FIRST, &queue_prompt(1), None).await;
    let before = expected.entries();
    assert_eq!(before.len(), 1);

    let capture = writer
        .capture_position(key)
        .await
        .expect("capture")
        .expect("log");
    let head = writer.head(key).await.expect("head").expect("log");
    let claimed =
        save_queue_change(&writer, key, &mut expected, FIRST, &claim_prompt(), None).await;
    let late_queue = writer.waiting_prompts(key).await.expect("waiting");
    let after = writer
        .capture_position(key)
        .await
        .expect("capture")
        .expect("log");
    stop.cancel();
    running.await.expect("writer stopped");

    assert_eq!(head.newest_event_number, queued);
    assert_eq!(capture.cut.event_number, queued);
    assert_eq!(capture.waiting, before);
    assert_ne!(late_queue, before, "the two reads straddled the claim");
    assert!(late_queue.is_empty());
    assert_eq!(after.cut.event_number, claimed);
    assert_eq!(after.waiting, expected.entries());
    assert_eq!(after.waiting, late_queue);
}

#[tokio::test]
async fn a_capture_queued_before_a_save_reads_the_entire_position_before_that_save() {
    let folder = tempfile::tempdir().expect("temp folder");
    let (writer, mut task) = open(folder.path(), manual_clock()).await;
    writer.run_startup_recovery().await.expect("repair");
    let session = session_input("lock-order");
    let head = writer.ensure_session(&session).await.expect("session");
    let key = &session.session_key;
    let command = queue_prompt(1);
    let submit = |command| {
        let event = writer.new_command_event(FIRST, SessionLogEventPayload::Command { command });
        writer
            .submit_events(key.clone(), None, vec![event])
            .expect("submitted")
    };
    let queued = submit(command.clone());
    let seed = task.requests.try_recv().expect("queued request");
    task.force_group(vec![seed]).await;
    let queued = queued
        .await
        .expect("answered")
        .expect("saved")
        .durable_end()
        .expect("queued");
    let mut expected = WaitingList::default();
    expected.apply(FIRST, queued, &command);

    // Poll the actual force, not just its receipt. Both futures now wait on the FIFO
    // mutex. A second lock for the queue would put that read behind the claim.
    let held = writer.store.lock().await;
    let mut capture = pin!(tokio::task::unconstrained(writer.capture_position(key)));
    assert!(futures_util::poll!(&mut capture).is_pending());
    let claimed = submit(claim_prompt());
    let claim = task.requests.try_recv().expect("claim request");
    let mut save = pin!(tokio::task::unconstrained(task.force_group(vec![claim])));
    assert!(futures_util::poll!(&mut save).is_pending());
    drop(held);

    let (position, ()) = tokio::join!(capture, save);
    let position = position.expect("capture").expect("log");
    let saved = claimed.await.expect("answered").expect("claim saved");
    assert_eq!(saved.durable_end(), Some(queued + 1));
    assert_eq!(position.history_id, head.history_id);
    assert_eq!(position.cut.event_number, queued);
    assert_eq!(position.waiting, expected.entries());
    assert!(
        writer
            .waiting_prompts(key)
            .await
            .expect("waiting")
            .is_empty()
    );
}
