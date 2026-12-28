//! Pause after subscribing, before selecting the saved head. The publisher
//! stays live and the follow has to drain it throughout the pause.
use crate::{
    support::{
        Rig, TestSession, body_of, finished, newest_page, next_within_turns, owner, reply, text_of,
    },
    v22_pages_against_live_writer::follow_from,
};
use switchboard_session_calls::{
    AuthorizedSessionEnding, FollowEnd, FollowFrame, FollowStart, SessionPosition, StartAgainReason,
};
use switchboard_session_events::{LivePartKind, LiveTextAddition};
use switchboard_session_log::SessionLogEventPayload;
use switchboard_session_payloads::SessionEventPayload;
use switchboard_session_read_service::ReadFollow;

async fn joining(
    rig: &Rig,
    session: &TestSession,
    start: FollowStart,
    bytes: u32,
) -> tokio::task::JoinHandle<ReadFollow> {
    let connection = rig.connect();
    let session = session.clone();
    let task =
        tokio::spawn(
            async move { follow_from(&connection, &owner(), &session, start, bytes).await },
        );
    rig.gate.follow_join_hold().until_waiting(1).await;
    task
}

async fn after_page(rig: &Rig, session: &TestSession) -> FollowStart {
    let page = body_of(newest_page(&rig.connect(), &owner(), session, 5).await);
    FollowStart::AfterPage {
        history_id: page.history_id,
        as_of: page.as_of,
    }
}

async fn open_item(rig: &Rig, session: &TestSession) {
    rig.writer
        .begin_live_part(
            &session.key,
            &"reply".parse().expect("item"),
            &"text".parse().expect("part"),
            LivePartKind::Text,
            1,
        )
        .expect("part");
    rig.save(
        session,
        SessionLogEventPayload::ItemOpened {
            item: reply("reply", 2, ""),
        },
    )
    .await;
}

fn append(rig: &Rig, session: &TestSession, from_byte: u32, text: &str) {
    rig.writer
        .append_live_text(
            &session.key,
            LiveTextAddition {
                item_id: "reply".parse().expect("item"),
                part_id: "text".parse().expect("part"),
                part_revision: 1,
                from_byte,
                text: text.to_owned(),
            },
        )
        .expect("append");
}

async fn next(stream: &mut ReadFollow) -> FollowFrame {
    next_within_turns(stream, 100_000)
        .await
        .expect("follow made progress without another publication")
}

async fn event(stream: &mut ReadFollow, expected: u64, body: &str) {
    let frame = next(stream).await;
    let FollowFrame::Event {
        position: SessionPosition::SavedHistory { event, .. },
        record,
        ..
    } = frame
    else {
        panic!("wanted event {expected}, received {frame:?}")
    };
    assert_eq!(event.get(), expected);
    let SessionEventPayload::Item { item } = record.payload else {
        panic!("item")
    };
    assert_eq!(text_of(&item), body);
}

#[tokio::test]
async fn first_save_after_restart_inside_the_join_is_delivered_even_if_the_session_falls_silent() {
    let rig = Rig::open().await;
    let session = rig.add_session("quiet", None, true).await;
    rig.save(&session, finished("one", 1, "one")).await;
    let from = after_page(&rig, &session).await;
    let rig = rig.restart(true).await;
    assert!(
        rig.writer
            .subscribe_live(&session.key)
            .expect("subscribe")
            .history_id
            .is_none()
    );
    let held = rig.gate.follow_join_hold().hold().await;
    let task = joining(&rig, &session, from, 1 << 20).await;
    rig.save(&session, finished("two", 2, "two")).await;
    drop(held);
    let mut stream = task.await.expect("joined");
    event(&mut stream, 2, "two").await;
    assert!(next_within_turns(&mut stream, 512).await.is_none());
    rig.save(&session, finished("three", 3, "three")).await;
    event(&mut stream, 3, "three").await;
}

#[tokio::test]
async fn an_older_baseline_replays_the_correction_and_finish_without_stale_open_text() {
    let rig = Rig::open().await;
    let session = rig.add_session("finished", None, true).await;
    rig.save(&session, finished("one", 1, "original")).await;
    let page = body_of(newest_page(&rig.connect(), &owner(), &session, 5).await);
    open_item(&rig, &session).await;
    append(&rig, &session, 0, "copied");
    let held = rig.gate.follow_join_hold().hold().await;
    let task = joining(
        &rig,
        &session,
        FollowStart::BaselineAsOf {
            as_of: Some(page.as_of),
        },
        1 << 20,
    )
    .await;
    rig.save(
        &session,
        SessionLogEventPayload::ItemCorrected {
            item: reply("one", 1, "corrected"),
        },
    )
    .await;
    append(&rig, &session, 6, " buffered");
    rig.save(&session, finished("reply", 2, "final")).await;
    drop(held);
    let mut stream = task.await.expect("joined");
    rig.save(&session, finished("sentinel", 3, "last")).await;
    let FollowFrame::Baseline { items, as_of, .. } = next(&mut stream).await else {
        panic!("baseline")
    };
    assert_eq!(as_of, page.as_of);
    assert_eq!(items, page.items);
    for (number, body) in [(2, ""), (3, "corrected"), (4, "final"), (5, "last")] {
        event(&mut stream, number, body).await;
    }
}

#[tokio::test]
async fn an_item_opened_during_the_join_sends_its_first_text_on_the_batch_tick() {
    use router_clock::RuntimeClock as _;
    use switchboard_session_read_service::ReadLimits;

    let rig = Rig::open().await;
    let session = rig.add_session("batch", None, true).await;
    let held = rig.gate.follow_join_hold().hold().await;
    let task = joining(
        &rig,
        &session,
        FollowStart::BaselineAsOf { as_of: None },
        1 << 20,
    )
    .await;
    open_item(&rig, &session).await;
    append(&rig, &session, 0, "first ");
    append(&rig, &session, 6, "interval");
    drop(held);

    let mut stream = task.await.expect("joined");
    let FollowFrame::Baseline { as_of, items, .. } = next(&mut stream).await else {
        panic!("expected the saved baseline");
    };
    assert_eq!(as_of.get(), 1);
    assert_eq!(items, [reply("reply", 2, "")]);

    // Wait for the pump to arm its timer before advancing the only clock.
    let interval = ReadLimits::default().text_batch_interval;
    let deadline = rig.clock.monotonic_now().after(interval);
    for _ in 0..100_000 {
        if rig.clock.has_not_due_check_now(deadline) {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(rig.clock.has_not_due_check_now(deadline));
    assert!(next_within_turns(&mut stream, 512).await.is_none());
    rig.clock.advance(interval).expect("one batch tick");
    let FollowFrame::TextAddition {
        item_id,
        part_id,
        part_revision,
        from_byte,
        text,
        ..
    } = next(&mut stream).await
    else {
        panic!("expected batched text from the subscription");
    };
    assert_eq!((item_id.as_str(), part_id.as_str()), ("reply", "text"));
    assert_eq!((part_revision, from_byte), (1, 0));
    assert_eq!(text, "first interval");
    rig.save(&session, finished("reply", 2, "final")).await;
    event(&mut stream, 2, "final").await;
}

#[tokio::test]
async fn an_item_opened_during_a_held_read_keeps_more_than_one_broadcast_ring_of_text() {
    let rig = Rig::open().await;
    let session = rig.add_session("busy", None, true).await;
    let held = rig.gate.follow_join_hold().hold().await;
    let task = joining(&rig, &session, after_page(&rig, &session).await, 1 << 20).await;
    open_item(&rig, &session).await;
    for offset in 0..1100 {
        append(&rig, &session, offset, "x");
        tokio::task::yield_now().await;
    }
    drop(held);
    let mut stream = task.await.expect("joined");
    event(&mut stream, 1, "").await;
    append(&rig, &session, 1100, "!");
    rig.save(&session, finished("reply", 2, "final")).await;
    let mut seen = String::new();
    while seen.len() < 1101 {
        let FollowFrame::TextAddition {
            from_byte, text, ..
        } = next(&mut stream).await
        else {
            panic!("continuous text")
        };
        assert_eq!(usize::try_from(from_byte).expect("offset"), seen.len());
        seen.push_str(&text);
    }
    assert_eq!(seen, "x".repeat(1100) + "!");
    event(&mut stream, 2, "final").await;
}

#[tokio::test]
async fn the_join_buffer_uses_the_follow_byte_limit() {
    let rig = Rig::open().await;
    let session = rig.add_session("bounded", None, true).await;
    let held = rig.gate.follow_join_hold().hold().await;
    let task = joining(&rig, &session, after_page(&rig, &session).await, 128).await;
    rig.save(&session, finished("large", 1, &"x".repeat(512)))
        .await;
    let mut stream = task.await.expect("cut off during read");
    drop(held);
    assert!(matches!(
        next(&mut stream).await,
        FollowFrame::End {
            end: FollowEnd::Ended {
                ending: AuthorizedSessionEnding::CancelledOrTimedOut { .. },
                ..
            },
            ..
        }
    ));
}

#[tokio::test]
async fn replacement_during_the_join_discards_the_old_copy_and_prefix_only() {
    let rig = Rig::open().await;
    let session = rig.add_session("replace", None, true).await;
    open_item(&rig, &session).await;
    append(&rig, &session, 0, "old");
    let held = rig.gate.follow_join_hold().hold().await;
    let task = joining(
        &rig,
        &session,
        FollowStart::BaselineAsOf { as_of: None },
        1 << 20,
    )
    .await;
    append(&rig, &session, 3, " prefix");
    rig.writer
        .replace_history(&session.key, false)
        .await
        .expect("replace");
    open_item(&rig, &session).await;
    append(&rig, &session, 0, "new");
    drop(held);
    let mut stream = task.await.expect("joined");
    assert!(matches!(next(&mut stream).await,FollowFrame::Baseline{as_of,..} if as_of.get()==1));
    rig.save(&session, finished("reply", 2, "final")).await;
    assert!(
        matches!(next(&mut stream).await,FollowFrame::TextAddition{from_byte:0,text,..} if text=="new")
    );
    event(&mut stream, 2, "final").await;
    rig.writer
        .replace_history(&session.key, false)
        .await
        .expect("replace");
    assert!(matches!(
        next(&mut stream).await,
        FollowFrame::End {
            end: FollowEnd::Ended {
                ending: AuthorizedSessionEnding::StartAgain {
                    reason: StartAgainReason::HistoryReplaced,
                    ..
                },
                ..
            },
            ..
        }
    ));
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Open,
    FirstText,
    NextText,
    Finish,
    UncertainCorrection,
}

async fn run_steps(
    rig: &Rig,
    session: &TestSession,
    trigger: &std::sync::atomic::AtomicBool,
    steps: &[Step],
) {
    for step in steps {
        match step {
            Step::Open => open_item(rig, session).await,
            Step::FirstText => append(rig, session, 0, "ab"),
            Step::NextText => append(rig, session, 2, "cd"),
            Step::Finish => {
                rig.save(session, finished("reply", 2, "done")).await;
            }
            Step::UncertainCorrection => {
                trigger.store(true, std::sync::atomic::Ordering::SeqCst);
                let changed = rig.writer.new_event(SessionLogEventPayload::ItemCorrected {
                    item: reply("seed", 1, "new"),
                });
                assert!(
                    rig.writer
                        .commit_events(session.key.clone(), None, vec![changed])
                        .await
                        .is_err()
                );
                assert!(!trigger.load(std::sync::atomic::Ordering::SeqCst));
            }
        }
    }
}

// Read through a later sentinel, so a duplicate at the end also fails. The file
// supplies the event bodies. Only the schedule determines the allowed text.
async fn check_stream(
    stream: &mut ReadFollow,
    events: &[switchboard_session_log::StoredSessionLogEvent],
    after: u64,
    expected_text: Option<(u32, &str)>,
) {
    let mut live = String::new();
    let mut closed = expected_text.is_none();
    let mut copied = false;
    for saved in events.iter().filter(|row| row.event_number > after) {
        loop {
            match next(stream).await {
                FollowFrame::Event {
                    position: SessionPosition::SavedHistory { event, history_id },
                    record,
                    ..
                } => {
                    assert_eq!(history_id.as_str(), saved.history_id.as_str());
                    assert_eq!(event.get(), saved.event_number);
                    let SessionEventPayload::Item { item } = record.payload else {
                        panic!("item")
                    };
                    assert_eq!(Some(item.as_ref()), saved.record.payload.item());
                    if text_of(&item) == "done" {
                        closed = true;
                    }
                    break;
                }
                FollowFrame::OpenText {
                    item_id,
                    part_id,
                    part_revision,
                    text,
                    ..
                } => {
                    assert!(!closed && !copied && live.is_empty());
                    assert_eq!(
                        Some(part_revision),
                        expected_text.map(|(revision, _)| revision)
                    );
                    assert_eq!((item_id.as_str(), part_id.as_str()), ("reply", "text"));
                    copied = true;
                    live.push_str(text.text());
                }
                FollowFrame::TextAddition {
                    item_id,
                    part_id,
                    part_revision,
                    from_byte,
                    text,
                    ..
                } => {
                    assert!(!closed);
                    assert_eq!(
                        Some(part_revision),
                        expected_text.map(|(revision, _)| revision)
                    );
                    assert_eq!((item_id.as_str(), part_id.as_str()), ("reply", "text"));
                    assert_eq!(usize::try_from(from_byte).expect("offset"), live.len());
                    live.push_str(&text);
                }
                other => panic!("unexpected frame {other:?}"),
            }
        }
    }
    assert_eq!(live, expected_text.map_or("", |(_, text)| text));
}

async fn schedule(
    before: usize,
    through: usize,
    correction: usize,
    landed: bool,
    restart: bool,
) -> history::Window {
    use std::sync::{Arc, atomic::AtomicBool};
    let trigger = Arc::new(AtomicBool::new(false));
    let rig = Rig::configured(Default::default(), |store| {
        if landed {
            store.with_lost_answer_for_test(trigger.clone())
        } else {
            store.with_unsaved_group_for_test(trigger.clone())
        }
    })
    .await;
    let session = rig.add_session("generated", None, true).await;
    rig.save(&session, finished("seed", 1, "old")).await;
    let mut steps = vec![Step::Open, Step::FirstText, Step::NextText, Step::Finish];
    steps.insert(correction, Step::UncertainCorrection);
    run_steps(&rig, &session, &trigger, &steps[..before]).await;
    let page = body_of(newest_page(&rig.connect(), &owner(), &session, 5).await);
    let held = rig.gate.follow_join_hold().hold().await;
    let start = joining(
        &rig,
        &session,
        FollowStart::AfterPage {
            history_id: page.history_id.clone(),
            as_of: 0_u64.into(),
        },
        1 << 20,
    )
    .await;
    let position = FollowStart::AfterPosition {
        position: SessionPosition::SavedHistory {
            history_id: page.history_id,
            event: page.as_of,
        },
    };
    let resumed = {
        let connection = rig.connect();
        let session = session.clone();
        tokio::spawn(async move {
            follow_from(&connection, &owner(), &session, position, 1 << 20).await
        })
    };
    rig.gate.follow_join_hold().until_waiting(2).await;
    run_steps(&rig, &session, &trigger, &steps[before..through]).await;
    drop(held);
    let mut start = start.await.expect("start");
    let mut resumed = resumed.await.expect("resume");
    run_steps(&rig, &session, &trigger, &steps[through..]).await;
    // A later confirmed group forces the writer to settle the missing receipt.
    rig.save(&session, finished("sentinel", 3, "last")).await;
    let file = rig
        .writer
        .durable_cut(&session.key, 0)
        .await
        .expect("read")
        .expect("log");
    assert_eq!(file.durable_end, 4 + u64::from(landed));
    assert_eq!(file.events.len(), 4 + usize::from(landed));
    assert_eq!(
        file.events.iter().any(|row| matches!(
            row.record.payload,
            SessionLogEventPayload::ItemCorrected { .. }
        )),
        landed
    );
    let expected = (!steps[..through].contains(&Step::Finish)).then_some((1, "abcd"));
    check_stream(&mut start, &file.events, 0, expected).await;
    check_stream(&mut resumed, &file.events, page.as_of.get(), expected).await;
    if restart {
        drop((start, resumed));
        history::restart_while_joining(rig, &session, file.durable_end).await
    } else {
        let window = history::replace_while_joining(&rig, &session, correction).await;
        for stream in [&mut start, &mut resumed] {
            assert!(matches!(
                next(stream).await,
                FollowFrame::End {
                    end: FollowEnd::Ended {
                        ending: AuthorizedSessionEnding::StartAgain {
                            reason: StartAgainReason::HistoryReplaced,
                            ..
                        },
                        ..
                    },
                    ..
                }
            ));
        }
        window
    }
}

#[test]
fn joins_match_the_file_through_delayed_publication_and_uncertain_saves() {
    use hegel::generators as gs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let slots: [AtomicUsize; 6] = Default::default();
    let outcomes: [AtomicUsize; 4] = Default::default();
    let windows = history::WindowCounts::default();
    hegel::Hegel::new(|case: hegel::TestCase| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        // Visit every possible pause in each generated order. Vary where the
        // page and subscription precede that pause and where the correction lands.
        let correction = usize::from(case.draw(gs::integers::<u8>().max_value(4)));
        let phase = usize::from(case.draw(gs::integers::<u8>().max_value(3)));
        for through in 0_u8..=5 {
            let before = case.draw(gs::integers::<u8>().max_value(through));
            let through = usize::from(through);
            let outcome = (phase + through) % 4;
            let window = runtime.block_on(Box::pin(schedule(
                usize::from(before),
                through,
                correction,
                outcome % 2 == 1,
                outcome >= 2,
            )));
            windows.record(window);
            slots[through].fetch_add(1, Ordering::Relaxed);
            outcomes[outcome].fetch_add(1, Ordering::Relaxed);
        }
    })
    .settings(hegel::Settings::new().test_cases(8))
    .run();
    windows.assert_covered();
    eprintln!("join pauses {slots:?}, replacement/restart × unsaved/saved {outcomes:?}");
    for count in slots.iter().chain(&outcomes) {
        assert!(count.load(Ordering::Relaxed) > 0);
    }
}

#[path = "follow_history.rs"]
mod history;

// Each row keeps the recording's position, event kind, turn and item relationships.
// The fixture replaces private references, identities, content, times and digests.
type Recorded = (u64, String, SessionLogEventPayload);

fn expected_turn(previous: Option<String>, payload: &SessionLogEventPayload) -> Option<String> {
    use SessionLogEventPayload as Saved;
    match payload {
        Saved::TurnStarted { turn_id } => Some(turn_id.as_str().to_owned()),
        Saved::TurnEnded { turn_id, .. } | Saved::TurnInterrupted { turn_id } => {
            assert_eq!(previous.as_deref(), Some(turn_id.as_str()));
            None
        }
        _ => previous,
    }
}

async fn recorded_event(
    stream: &mut ReadFollow,
    row: &Recorded,
    ordinal: u32,
    open: &mut Option<String>,
) {
    use SessionLogEventPayload as Saved;
    use serde_json::json;
    let FollowFrame::Event {
        ordinal: received,
        position: SessionPosition::SavedHistory { event, .. },
        record,
    } = next(stream).await
    else {
        panic!("missing saved event {}", row.0)
    };
    assert_eq!(u32::from(received), ordinal);
    assert_eq!(event.get(), row.0);
    assert!(record.request_id.is_empty());
    let expected = match &row.2 {
        Saved::TurnStarted { turn_id } => {
            json!({"kind":"turnChanged","state":"running","turnId":turn_id})
        }
        Saved::TurnEnded { turn_id, .. } => {
            json!({"kind":"turnChanged","state":"ended","turnId":turn_id})
        }
        Saved::ApprovalWaitOpened { turn_id, .. } | Saved::ApprovalWaitClosed { turn_id, .. } => {
            json!({"kind":"approvalsChanged","turnId":turn_id})
        }
        Saved::Command { .. } => json!({"kind":"receiptStep"}),
        Saved::TitleChanged { title } => json!({"kind":"titleChanged","title":title}),
        item => json!({"kind":"item","item":item.item().expect("recorded item")}),
    };
    assert_eq!(
        serde_json::to_value(&record.payload).expect("payload"),
        expected,
        "event {}",
        row.0
    );
    if let SessionEventPayload::TurnChanged { turn_id, state, .. } = record.payload {
        *open = match state {
            switchboard_session_payloads::TurnState::Running => Some(turn_id.as_str().to_owned()),
            _ => {
                assert_eq!(open.as_deref(), Some(turn_id.as_str()));
                None
            }
        };
    }
}

async fn recording_schedule(case: &hegel::TestCase, reached: &mut [usize; 183]) {
    use crate::support::{limit, person, ticket_reader, workspace};
    use hegel::generators as gs;
    use switchboard_session_calls::{FollowRequest, ReadContractVersion};
    use switchboard_session_ports::SessionReadPort;
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("recorded", Some(&shared), true).await;
    let reader = ticket_reader(person(2), &[&shared]);
    let initial = body_of(newest_page(&rig.connect(), &reader, &session, 1).await);
    assert_eq!(initial.as_of.get(), 0);
    assert!(initial.open_turn_id.is_none());
    let history = initial.history_id;
    let after_page = |n: u64| FollowStart::AfterPage {
        history_id: history.clone(),
        as_of: n.into(),
    };
    let follow = async |start, read_version| {
        rig.connect()
            .follow(
                &reader,
                FollowRequest {
                    address: session.address.clone(),
                    start,
                    read_version,
                    max_bytes: limit(1 << 20),
                },
            )
            .await
    };
    let mut v1 = follow(after_page(0), ReadContractVersion::V1).await;
    let mut live = follow(after_page(0), ReadContractVersion::V2).await;
    let mut rows: Vec<Recorded> =
        serde_json::from_str(include_str!("claude_follow.json")).expect("recording");
    assert_eq!(rows.len(), 182);
    rows.push((
        183,
        String::new(),
        SessionLogEventPayload::TitleChanged {
            title: "sentinel".into(),
        },
    ));
    let mut turns = vec![None];
    let mut current = None;
    let mut old_ordinal = 0;
    for row in &rows {
        let mut event = rig.writer.new_event(row.2.clone());
        event.request_id.clone_from(&row.1);
        event.context.router_run_id = Some(crate::support::RUN.to_owned());
        let commit = rig
            .writer
            .commit_events(session.key.clone(), None, vec![event])
            .await
            .expect("save");
        assert_eq!(commit.durable_end(), Some(row.0));
        let expected = expected_turn(turns.last().expect("previous").clone(), &row.2);
        recorded_event(
            &mut live,
            row,
            u32::try_from(row.0).expect("ordinal"),
            &mut current,
        )
        .await;
        assert_eq!(current, expected);
        let page = body_of(newest_page(&rig.connect(), &reader, &session, 1).await);
        assert_eq!(page.as_of.get(), row.0);
        assert_eq!(
            page.open_turn_id.as_ref().map(|t| t.as_str()),
            expected.as_deref()
        );
        turns.push(expected);
        // Freeze the former v1 bytes independently of the new event projection.
        let payload = if let Some(item) = row.2.item() {
            format!(
                r#"{{"kind":"item","item":{}}}"#,
                serde_json::to_string(item).expect("item")
            )
        } else if row.2.is_receipt() {
            r#"{"kind":"receiptStep"}"#.to_owned()
        } else if row.0 == 183 {
            r#"{"kind":"titleChanged","title":"sentinel"}"#.to_owned()
        } else {
            continue;
        };
        old_ordinal += 1;
        let frozen = format!(
            r#"{{"kind":"event","ordinal":{old_ordinal},"position":{{"kind":"savedHistory","historyId":"{}","event":"{}"}},"record":{{"formatVersion":1,"encoding":"plainJson","requestId":"","payload":{payload}}}}}"#,
            history.as_str(),
            row.0
        );
        assert_eq!(
            serde_json::to_vec(&next(&mut v1).await).expect("v1"),
            frozen.as_bytes()
        );
    }
    assert_eq!(old_ordinal, 157);
    assert!(current.is_none());
    let rotation = usize::from(case.draw(gs::integers::<u8>().max_value(182)));
    for index in 0..183 {
        let cut = (index + rotation) % 183;
        let n = u64::try_from(cut).expect("position");
        let resume = if case.draw(gs::booleans()) {
            after_page(n)
        } else {
            FollowStart::AfterPosition {
                position: SessionPosition::SavedHistory {
                    history_id: history.clone(),
                    event: n.into(),
                },
            }
        };
        let mut replay = follow(resume, ReadContractVersion::V2).await;
        let mut baseline = follow(
            FollowStart::BaselineAsOf {
                as_of: Some(n.into()),
            },
            ReadContractVersion::V2,
        )
        .await;
        let FollowFrame::Baseline {
            as_of,
            open_turn_id,
            history_id,
            ..
        } = next(&mut baseline).await
        else {
            panic!("baseline at {cut}")
        };
        assert_eq!(history_id, history);
        assert_eq!(as_of.get(), n);
        let mut from_baseline = open_turn_id.map(|id| id.as_str().to_owned());
        let mut resumed = turns[cut].clone();
        assert_eq!(from_baseline, resumed, "at {cut}");
        for row in &rows[cut..] {
            let ordinal = u32::try_from(row.0 - n).expect("ordinal");
            recorded_event(&mut replay, row, ordinal, &mut resumed).await;
            recorded_event(&mut baseline, row, ordinal + 1, &mut from_baseline).await;
            let saved = &turns[usize::try_from(row.0).expect("index")];
            assert_eq!(&from_baseline, saved);
            assert_eq!(&resumed, saved);
        }
        reached[cut] += 1;
    }
}

#[test]
fn generated_reconnects_cover_every_position_of_the_claude_recording() {
    let mut reached = [0; 183];
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    hegel::Hegel::new(|case| runtime.block_on(Box::pin(recording_schedule(&case, &mut reached))))
        .settings(hegel::Settings::new().test_cases(2).seed(Some(1388)))
        .run();
    assert!(reached.iter().all(|count| *count >= 2));
    eprintln!(
        "checked 183 cuts including zero, minimum schedules per cut {:?}",
        reached.iter().min()
    );
}
