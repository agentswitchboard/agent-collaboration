//! A v0.1.256 log with the title and item indexes, before the archive request marker.
use crate::session_log_fixtures::{AT_MS, event_with_request};
use serde_json::json;
use switchboard_session_log::{
    BodyBlobRead, CommandEndOutcome, CommandEvent, CommandReceipt, PlacedUnseenPrompt, PromptVerb,
    QueuePauseReason, ReceiptAction, SessionLogDecodeError, SessionLogEventPayload,
    SessionLogGroupMember, SessionLogKey, SessionLogMemberOutcome, SessionLogStore,
    SessionLogStoreError, StoredTitle, WaitingState,
};
use switchboard_session_payloads::CommandRefusalCode;

mod released_rows;
use released_rows::{
    BLOB, DAMAGED, EventRow, GOOD, QUEUE, QUEUE_RECEIPTS, RECEIPTS, ReceiptRow, SENDER, TITLE, id,
    inline_part, large_part, queue_events, released_events, write_released_log,
};

async fn check_receipts_and_answers(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    base: u32,
    expected: &[EventRow],
    receipts: &[ReceiptRow],
) {
    let head = store.head(key).await.expect("read head").expect("history");
    assert_eq!(head.session_log_id, id(base));
    assert_eq!(head.history_id.as_str(), id(base + 1));
    assert_eq!(
        head.newest_event_number,
        u64::try_from(expected.len()).expect("event count")
    );
    let events = store
        .events_after(&head.history_id, 0, 100)
        .await
        .expect("all events");
    assert_eq!(events.len(), expected.len());
    for (index, (event, (request, body))) in events.iter().zip(expected).enumerate() {
        let number = u32::try_from(index).expect("offset") + 1;
        assert_eq!(event.event_number, u64::from(number));
        assert_eq!(event.event_id.as_str(), id(base + 100 + number));
        assert_eq!(event.history_id, head.history_id);
        assert_eq!(event.record.format_version, 1);
        assert_eq!(event.record.encoding, "plainJson");
        assert_eq!(event.record.request_id, id(*request));
        assert_eq!(
            serde_json::to_value(&event.record.payload).expect("decoded event"),
            *body,
            "event {number}"
        );
    }

    for &(request, state, first, last, turn, refusal) in receipts {
        let request_id = id(request);
        let row = store
            .receipt(key, &request_id)
            .await
            .expect("read receipt")
            .expect("saved receipt");
        assert_eq!(row.request_id, request_id);
        assert_eq!(row.sender_person_id, SENDER);
        assert_eq!(
            row.content_sha256,
            (state != "retired").then(|| "a".repeat(64))
        );
        assert_eq!(json!(row.state), state);
        assert_eq!(row.receipt_event_number, u64::from(first));
        assert_eq!(row.latest_event_number, u64::from(last));
        assert_eq!(row.turn_id, turn.map(id));
        assert_eq!(json!(row.refusal), json!(refusal));

        // v0.1.256 switchboard-session-command-service/src/saved_answer.rs
        // replays these events in order, including the title or queue action.
        let answer = store
            .request_events(key, &request_id)
            .await
            .expect("saved answer");
        let original: Vec<_> = events
            .iter()
            .filter(|event| event.record.request_id == request_id)
            .cloned()
            .collect();
        assert!(!original.is_empty());
        assert_eq!(answer, original, "request {request}");
        if matches!(request, 22 | 24) {
            let third = answer.get(2).expect("hand-back event");
            let SessionLogEventPayload::Command { command } = &third.record.payload else {
                panic!("missing hand-back for {request}");
            };
            assert_eq!(command.kind(), "commandHandedBack");
        }
    }
}

async fn check_returned_queue(store: &mut SessionLogStore, key: &SessionLogKey) {
    let waiting = store.waiting_prompts(key).await.expect("waiting list");
    assert_eq!(waiting.unreadable_request_ids, [id(23)]);
    assert!(waiting.has_paused && waiting.has_queued);
    assert_eq!(waiting.entry_count(), 3);
    let capture = store
        .capture_position(key)
        .await
        .expect("capture")
        .expect("queue session");
    assert_eq!(capture.cut.event_number, 11);
    assert_eq!(capture.waiting, waiting.entries);
    assert_eq!(
        capture.unreadable_request_ids,
        waiting.unreadable_request_ids
    );

    let folded = store
        .rebuild_waiting_prompts_from_log(key)
        .await
        .expect("queue history");
    let [first, middle, last] = folded.as_slice() else {
        panic!("expected three original entries")
    };
    assert_eq!(waiting.entries, [first.clone(), last.clone()]);
    assert!(
        waiting
            .entries
            .iter()
            .all(|entry| entry.hold_reason.is_none())
    );
    for (entry, request, order, version, state, text) in [
        (first, 22, 1, 3, WaitingState::Paused, "first"),
        (middle, 23, 2, 2, WaitingState::Paused, "middle"),
        (last, 24, 3, 4, WaitingState::Queued, "last"),
    ] {
        assert_eq!(entry.request_id.as_str(), id(request));
        assert_eq!(
            (entry.order, entry.version, entry.state),
            (order, version, state)
        );
        assert_eq!(entry.queued_event_number, u64::from(order));
        assert_eq!(
            json!(entry.prompt.parts),
            json!([{"kind":"text","text":text}])
        );
        assert_eq!(entry.authority.person_id.as_str(), SENDER);
        assert_eq!(
            entry
                .authority
                .ticket
                .as_ref()
                .expect("ticket")
                .signing_key_id
                .as_str(),
            id(601)
        );
    }
}

async fn check_prompt_and_title_indexes(store: &mut SessionLogStore, key: &SessionLogKey) {
    let waiting = store.waiting_prompts(key).await.expect("waiting list");
    assert!(waiting.unreadable_request_ids.is_empty());
    assert!(waiting.has_paused && waiting.has_queued);
    let waiting = waiting.entries;
    assert_eq!(
        waiting,
        store
            .rebuild_waiting_prompts_from_log(key)
            .await
            .expect("fold")
    );
    assert_eq!(waiting.len(), 3);
    assert!(waiting.iter().all(|entry| entry.hold_reason.is_none()));
    for (entry, (request, order, version, state, number, part)) in waiting.iter().zip([
        (14, 1, 2, WaitingState::Queued, 32, inline_part()),
        (16, 2, 1, WaitingState::Queued, 36, large_part()),
        (17, 3, 1, WaitingState::Paused, 37, inline_part()),
    ]) {
        assert_eq!(entry.request_id.as_str(), id(request));
        assert_eq!(
            (
                entry.order,
                entry.version,
                entry.state,
                entry.queued_event_number
            ),
            (order, version, state, number)
        );
        assert_eq!(
            json!(entry.prompt),
            json!({"verb":{"kind":"queue"},"parts":[part],"expiresAtMs":1900000000000_u64})
        );
        assert_eq!(
            json!(entry.authority),
            json!({"personId":SENDER,"workspaces":[]})
        );
    }
    let placed = store.placed_unseen_prompts(key).await.expect("placed");
    assert_eq!(
        placed,
        vec![PlacedUnseenPrompt {
            request_id: id(3),
            verb: PromptVerb::Start { auto: true },
            turn_id: id(303).parse().expect("turn"),
            user_item_id: id(403).parse().expect("item"),
        }]
    );
    let title = StoredTitle {
        session_key: key.clone(),
        title: TITLE.into(),
        title_event_number: 15,
        central_published_event_number: None,
    };
    assert_eq!(
        store.latest_title(key).await.expect("latest"),
        Some(title.clone())
    );
    let unpublished = store.unpublished_titles().await.expect("unpublished");
    assert_eq!(unpublished.titles, vec![title]);
    assert_eq!(unpublished.skipped, Default::default());
    let body = store
        .read_body_blob(key, &BLOB.parse().expect("blob"), 0, None)
        .await
        .expect("large body");
    assert!(
        matches!(body,BodyBlobRead::Bytes{total_bytes:1_000_000,bytes} if bytes==vec![b'a';1_000_000])
    );
}

async fn save_commands(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    request: &str,
    commands: Vec<CommandEvent>,
) {
    let events = commands
        .into_iter()
        .map(|command| {
            event_with_request(store, request, SessionLogEventPayload::Command { command })
        })
        .collect();
    let outcomes = store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events,
            }],
            AT_MS,
        )
        .await
        .expect("commit");
    assert!(
        matches!(
            outcomes.as_slice(),
            [SessionLogMemberOutcome::EventsSaved { .. }]
        ),
        "{outcomes:?}"
    );
}

async fn archive_after_upgrade(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    base: u32,
    request: u32,
) {
    // Follow lifecycle_commands.rs through the public writer. Only an ended
    // archive may satisfy completed_archive, even with other ended receipts.
    let archive = id(request);
    let receipt = CommandReceipt {
        sender: SENDER.parse().expect("person"),
        content_sha256: "c".repeat(64).parse().expect("digest"),
        action: ReceiptAction::Archive,
    };
    save_commands(
        store,
        key,
        &archive,
        vec![
            CommandEvent::Received { receipt },
            CommandEvent::Claimed {
                turn_id: None,
                admission_id: id(500 + request),
            },
        ],
    )
    .await;
    assert_eq!(
        store.completed_archive(&id(base)).await.expect("claim"),
        None
    );
    save_commands(
        store,
        key,
        "",
        vec![CommandEvent::QueuePaused {
            waiting_reason: None,
            reason: QueuePauseReason::UserInterrupt,
        }],
    )
    .await;
    let waiting = store.waiting_prompts(key).await.expect("parked queue");
    assert!(!waiting.has_queued);
    assert_eq!(waiting.entry_count(), 3);
    let readable = waiting
        .entries
        .iter()
        .map(|entry| entry.request_id.as_str());
    for request in readable.chain(waiting.unreadable_request_ids.iter().map(String::as_str)) {
        save_commands(
            store,
            key,
            request,
            vec![CommandEvent::Ended {
                outcome: CommandEndOutcome::FailedBeforeEffect {
                    reason: CommandRefusalCode::SessionArchived,
                },
            }],
        )
        .await;
        let ended = store
            .receipt(key, request)
            .await
            .expect("read")
            .expect("archived receipt");
        assert_eq!(ended.refusal, Some(CommandRefusalCode::SessionArchived));
    }
    if base == GOOD {
        store
            .release_body_blob(&BLOB.parse().expect("blob"), AT_MS)
            .await
            .expect("release");
    }
    save_commands(
        store,
        key,
        &archive,
        vec![CommandEvent::Ended {
            outcome: CommandEndOutcome::Done,
        }],
    )
    .await;
    let waiting = store.waiting_prompts(key).await.expect("after archive");
    assert_eq!(waiting.entry_count(), 0);
    assert!(
        store
            .rebuild_waiting_prompts_from_log(key)
            .await
            .expect("archived history")
            .is_empty()
    );
    assert_eq!(
        store.completed_archive(&id(base)).await.expect("archive"),
        Some(archive)
    );
    assert_eq!(
        store
            .completed_archive(&id(DAMAGED))
            .await
            .expect("other log"),
        None
    );
}

#[tokio::test]
async fn released_receipts_replay_beside_a_damaged_session_and_only_a_new_archive_counts() {
    let root = tempfile::tempdir().expect("tempdir");
    let path = root
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
    let events = released_events();
    let queue_events = queue_events();
    assert_eq!(events.len(), 37);
    assert_eq!(queue_events.len(), 11);
    write_released_log(&path, &events, &queue_events).await;
    let mut store = SessionLogStore::open(&path).await.expect("upgrade log");

    for log in [GOOD, DAMAGED, QUEUE] {
        assert_eq!(
            store.completed_archive(&id(log)).await.expect("no archive"),
            None
        );
    }
    let damaged = SessionLogKey::new("damaged");
    let good = SessionLogKey::new("good");
    assert!(matches!(
        store.placed_unseen_prompts(&damaged).await,
        Err(SessionLogStoreError::Decode(SessionLogDecodeError::Body(_)))
    ));
    assert!(matches!(
        store.request_events(&damaged, &id(18)).await,
        Err(SessionLogStoreError::Decode(SessionLogDecodeError::Body(_)))
    ));
    assert_eq!(
        store
            .sessions_with_placed_prompts()
            .await
            .expect("recovery keys"),
        vec![damaged, good.clone()]
    );
    check_receipts_and_answers(&mut store, &good, GOOD, &events, RECEIPTS).await;
    check_prompt_and_title_indexes(&mut store, &good).await;
    let queue = SessionLogKey::new("queue");
    check_receipts_and_answers(&mut store, &queue, QUEUE, &queue_events, QUEUE_RECEIPTS).await;
    check_returned_queue(&mut store, &queue).await;
    // Write the new reasons only after the released log has been upgraded.
    let fork_refusals = [
        (20, CommandRefusalCode::ForkUnavailable),
        (21, CommandRefusalCode::ForkRefused),
    ];
    for (number, reason) in fork_refusals {
        let request = id(number);
        save_commands(
            &mut store,
            &good,
            &request,
            vec![
                CommandEvent::Received {
                    receipt: CommandReceipt {
                        sender: SENDER.parse().expect("person"),
                        content_sha256: "b".repeat(64).parse().expect("digest"),
                        action: ReceiptAction::Fork { cut_item_id: None },
                    },
                },
                CommandEvent::Claimed {
                    turn_id: None,
                    admission_id: id(500 + number),
                },
                CommandEvent::Ended {
                    outcome: CommandEndOutcome::FailedBeforeEffect { reason },
                },
            ],
        )
        .await;
    }
    store.close().await.expect("close upgraded log");
    let mut store = SessionLogStore::open(&path)
        .await
        .expect("reopen upgraded log");
    for (number, reason) in fork_refusals {
        let request = id(number);
        let receipt = store
            .receipt(&good, &request)
            .await
            .expect("receipt")
            .expect("fork");
        assert_eq!(receipt.refusal, Some(reason));
        let events = store
            .request_events(&good, &request)
            .await
            .expect("saved fork");
        assert_eq!(events.len(), 3);
        assert_eq!(
            events[2].record.payload,
            SessionLogEventPayload::Command {
                command: CommandEvent::Ended {
                    outcome: CommandEndOutcome::FailedBeforeEffect { reason }
                },
            }
        );
    }
    check_returned_queue(&mut store, &queue).await;
    archive_after_upgrade(&mut store, &good, GOOD, 19).await;
    archive_after_upgrade(&mut store, &queue, QUEUE, 26).await;
}

#[tokio::test]
async fn a_0_1_256_queued_claim_returns_once_without_releasing_it() {
    let root = tempfile::tempdir().unwrap();
    let path = root
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
    write_released_log(&path, &released_events(), &queue_events()).await;
    let key = SessionLogKey::new("orphan");
    for _ in 0..2 {
        let mut store = SessionLogStore::open(&path).await.unwrap();
        store.repair_open_work(AT_MS).await.unwrap();
        let cut = store.capture_position(&key).await.unwrap().unwrap();
        assert_eq!(cut.cut.event_number, 3);
        assert_eq!(
            cut.waiting,
            store.rebuild_waiting_prompts_from_log(&key).await.unwrap()
        );
        assert!(
            matches!(&cut.waiting[..], [entry] if entry.request_id.as_str()==id(40) && entry.order == 1 && entry.hold_reason == Some(switchboard_session_payloads::WaitingReason::MayHaveBeenSent))
        );
        let receipt = store.receipt(&key, &id(40)).await.unwrap().unwrap();
        assert_eq!(
            receipt.state,
            switchboard_session_payloads::CommandReceiptState::Claimed
        );
        assert_eq!(receipt.latest_event_number, 2);
        store.close().await.unwrap();
    }
}
