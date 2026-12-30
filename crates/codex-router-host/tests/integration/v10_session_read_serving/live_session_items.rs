//! DEL-12 on a V10 stack: the items of a real ACP turn, told by the live agent at
//! `cursor-local`, go through the production session owner, durable publisher and session log
//! to a reader that follows from before the turn, to a page and to a search, each item under
//! one id and saved once.
//!
//! A message the follower sees opened carries its text as live text: the stack's injected
//! clock never moves, so the read service sends an item's waiting text just before its finish,
//! and that text rebuilds exactly the body the finish saves.

use std::collections::BTreeMap;

use serde_json::Value;
use switchboard_session_calls::{
    FollowFrame, FollowRequest, FollowStart, IssuedPosition, PageRequest, PageSelector,
    ReadContractVersion, SearchRequest, SearchSelector, SessionPosition,
};
use switchboard_session_payloads::{Item, ItemId, SessionEventPayload, TurnOutcome, TurnState};
use workspace_ids::HistoryId;

use super::live_session::{create_live_session, prompt};
use super::read_client::{FollowStream, ticket_credential};
use super::stack::V10Stack;

/// The agent's lifecycle profile answers this prompt with a message, a finished tool call and
/// a second message, then ends the turn.
const TOOL_TURN_PROMPT: &str = "semantic-error";

fn limit(value: u32) -> std::num::NonZeroU32 {
    std::num::NonZeroU32::new(value).expect("positive")
}

/// Classifies a follow wire `Item` frame as `"opened"` or `"finished"` for this fixture's
/// non-empty messages (`"before"` / `"after"`) and `Completed` tool call
/// (`SessionEventPayload::Item` carries no separate lifecycle tag on the follow wire):
/// - `toolCall`: terminal `ToolState` (`completed`/`failed`/`declined`) is `"finished"`, others `"opened"`.
/// - `message`/`thinking`: empty text is the DEL-12 opening shell (`"opened"`; an empty final
///   message would also match here outside this fixture), non-empty is `"finished"`.
/// - Any other body (e.g. session note): `"finished"`.
fn item_lifecycle_kind(item: &Value) -> &'static str {
    let inner = &item["body"]["body"];
    match inner["kind"].as_str() {
        Some("toolCall") => match inner["call"]["state"]["kind"].as_str() {
            Some("completed" | "failed" | "declined") => "finished",
            _ => "opened",
        },
        Some("message" | "thinking")
            if inner["text"]["text"]
                .as_str()
                .unwrap_or_default()
                .is_empty() =>
        {
            "opened"
        }
        _ => "finished",
    }
}

/// The id, lifecycle kind (`"opened"` or `"finished"`), and item body of a follow `item` event.
fn item_frame(message: &Value) -> Option<(String, &'static str, Value)> {
    let frame = &message["params"]["frame"];
    let item = &frame["record"]["payload"]["item"];
    (frame["kind"] == "event" && frame["record"]["payload"]["kind"] == "item").then(|| {
        (
            item["id"].as_str().unwrap_or_default().to_owned(),
            item_lifecycle_kind(item),
            item.clone(),
        )
    })
}

#[tokio::test]
async fn a_live_turns_items_reach_a_follower_a_page_and_search_under_one_id_each() {
    let mut stack = V10Stack::start_live().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let target = create_live_session(&stack, "019f0000-0000-7000-8000-00000000f021").await;
    // An earlier exchange gives the session its log, so the follow below joins it live.
    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000f023",
        "the earlier exchange",
    )
    .await;
    let address = stack.address_of(&String::from(target.session_id.clone()));
    let follow_request = serde_json::to_value(FollowRequest {
        address: address.clone(),
        start: FollowStart::BaselineAsOf { as_of: None },
        max_bytes: limit(1 << 20),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("follow request");
    let mut follow = stack
        .reader
        .open_follow(&follow_request, &ticket)
        .await
        .expect("follow");
    let baseline = follow
        .next_message()
        .await
        .expect("baseline read")
        .expect("a baseline frame");
    let baseline_items = baseline["params"]["frame"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("expected baseline items, got {baseline}"));
    let mut earlier: Vec<String> = baseline_items
        .iter()
        .filter_map(|item| item["id"].as_str().map(str::to_owned))
        .collect();
    let mut saw_earlier_reply = baseline_items
        .iter()
        .any(|item| item["body"]["body"]["text"]["text"] == "beforeafter");
    // Drain any still-committing Turn 1 frames so `earlier` cleanly fences Turn 2.
    while !saw_earlier_reply {
        let message = follow
            .next_message()
            .await
            .expect("earlier frame read")
            .expect("the follow stays open");
        if let Some((id, _, item)) = item_frame(&message) {
            if !earlier.contains(&id) {
                earlier.push(id);
            }
            if item["body"]["body"]["text"]["text"] == "beforeafter" {
                saw_earlier_reply = true;
            }
        }
    }

    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000f022",
        TOOL_TURN_PROMPT,
    )
    .await;
    // Read the live follow stream through the turn's final finished reply ("after") before
    // querying page/search, so Turn 2's async durable commits have landed in SQLite.
    let mut followed: BTreeMap<String, Vec<(&'static str, Value)>> = BTreeMap::new();
    let mut told: BTreeMap<String, String> = BTreeMap::new();
    let mut saw_final_reply = false;
    while !saw_final_reply {
        let message = follow
            .next_message()
            .await
            .expect("frame read")
            .expect("the follow stays open");
        if let Some((id, lifecycle, item)) = item_frame(&message) {
            if item["body"]["body"]["kind"] == "message"
                && item["body"]["body"]["text"]["text"] == "after"
            {
                saw_final_reply = true;
            }
            followed.entry(id).or_default().push((lifecycle, item));
        }
        let frame = &message["params"]["frame"];
        if frame["kind"] == "textAddition" {
            let text = told
                .entry(frame["itemId"].as_str().expect("item id").to_owned())
                .or_default();
            assert_eq!(
                frame["fromByte"],
                Value::from(text.len()),
                "each addition continues the text told so far: {frame}"
            );
            text.push_str(frame["text"].as_str().expect("text"));
        }
    }
    let page_request = serde_json::to_value(PageRequest {
        address: address.clone(),
        selector: PageSelector::Newest,
        limit: limit(20),
        max_bytes: limit(1 << 20),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("page request");
    let page = stack
        .reader
        .call("session_read_page", &page_request, Some(&ticket))
        .await
        .expect("page exchange")
        .structured();
    let paged: BTreeMap<String, Value> = page["body"]["items"]
        .as_array()
        .expect("page items")
        .iter()
        .map(|item| (item["id"].as_str().expect("id").to_owned(), item.clone()))
        .collect();
    let turn_items: BTreeMap<&String, &Value> = paged
        .iter()
        .filter(|(id, _)| !earlier.contains(id))
        .collect();
    let search_request = serde_json::to_value(SearchRequest {
        machine_id: address.machine_id.clone(),
        selector: SearchSelector::Words {
            words: "before".parse().expect("words"),
        },
        limit: limit(10),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("search request");
    let search = stack
        .reader
        .call("session_read_search", &search_request, Some(&ticket))
        .await
        .expect("search exchange")
        .structured();

    assert!(
        saw_earlier_reply,
        "the earlier exchange's reply reached the follower: {baseline}"
    );
    assert_eq!(page["kind"], "ok", "{page}");
    let kinds: Vec<&str> = turn_items
        .values()
        .filter_map(|item| item["body"]["body"]["kind"].as_str())
        .collect();
    assert!(
        kinds.contains(&"message") && kinds.contains(&"toolCall"),
        "the turn's reply and its tool call were saved: {page}"
    );
    for (id, item) in &turn_items {
        let parsed = uuid::Uuid::parse_str(id).expect("the Router's item id is a UUID");
        assert_eq!(parsed.get_version_num(), 7, "item ids are UUIDv7");
        let frames = followed
            .get(*id)
            .unwrap_or_else(|| panic!("follower missed saved item {id}: {followed:?}"));
        let lifecycle_kinds: Vec<&str> = frames.iter().map(|(kind, _)| *kind).collect();
        assert!(
            matches!(
                lifecycle_kinds.as_slice(),
                ["finished"] | ["opened", "finished"]
            ),
            "every followed item must be strictly [\"finished\"] or [\"opened\", \"finished\"] \
             (never duplicate terminal or opening frames): id={id} kinds={lifecycle_kinds:?} frames={frames:?}"
        );
        assert_eq!(
            frames.last().map(|(_, body)| body),
            Some(*item),
            "the follower's final body matches the page: {frames:?} {item}"
        );
        assert!(
            frames
                .iter()
                .all(|(_, body)| body["order"] == item["order"]),
            "the follower and the page place the item alike: {frames:?} {item}"
        );
    }
    assert!(
        followed.keys().all(|id| turn_items.contains_key(id)),
        "the follower saw no item the turn did not save: {followed:?}"
    );
    let message_text = |item: &Value| item["body"]["body"]["text"]["text"].clone();
    let opened_messages: Vec<&String> = turn_items
        .iter()
        .filter(|(id, item)| item["body"]["body"]["kind"] == "message" && followed[**id].len() == 2)
        .map(|(id, _)| *id)
        .collect();
    assert!(
        !opened_messages.is_empty(),
        "a streamed message reached the follower opened before it finished: {followed:?}"
    );
    for id in opened_messages {
        let frames = &followed[id];
        assert_eq!(
            message_text(&frames[0].1),
            Value::from(""),
            "the opening saves no streamed text: {frames:?}"
        );
        assert_eq!(
            told.get(id).map(|text| Value::from(text.as_str())),
            Some(message_text(&frames[1].1)),
            "the live text rebuilds exactly the finished body"
        );
    }
    let turn_before_id = turn_items
        .iter()
        .find_map(|(id, item)| {
            (item["body"]["body"]["kind"] == "message"
                && item["body"]["body"]["text"]["text"] == "before")
                .then_some(id.as_str())
        })
        .unwrap_or_else(|| {
            panic!("Turn 2's \"before\" message missing from turn_items: {turn_items:?}")
        });
    let hit_ids: Vec<&str> = search["body"]["hits"]
        .as_array()
        .expect("search hits")
        .iter()
        .filter_map(|hit| hit["hit"]["itemId"].as_str())
        .collect();
    assert!(
        hit_ids.contains(&turn_before_id) && hit_ids.iter().all(|id| paged.contains_key(*id)),
        "search must find Turn 2's \"before\" message ({turn_before_id}) under its page id: {search}"
    );
    stack.stop().await;
}

fn assistant_reply(item: &Item, expected: &str) -> bool {
    use switchboard_session_payloads::{AssistantBody, ItemBody};
    matches!(
        &item.body,
        ItemBody::Assistant { body: AssistantBody::Message { text }, .. } if text.text() == expected
    )
}

pub(super) async fn next_checked_frame(stream: &mut FollowStream) -> FollowFrame {
    let message = stream
        .next_message()
        .await
        .expect("follow read")
        .expect("follow stays open");
    assert_eq!(
        message["method"],
        "notifications/switchboard/session_follow_frame"
    );
    super::live_claude_haiku::checked_follow(&message["params"]["frame"])
}

/// Every saved frame advances, including the boundary after the previous reply.
/// Every plain turn has the same reply, so also reject all previously seen items.
async fn follow_through_plain_reply(
    stream: &mut FollowStream,
    history: &HistoryId,
    after: IssuedPosition,
    known: &BTreeMap<ItemId, Item>,
) -> IssuedPosition {
    let mut previous = after;
    loop {
        match next_checked_frame(stream).await {
            FollowFrame::Event {
                position: SessionPosition::SavedHistory { history_id, event },
                record,
                ..
            } => {
                assert_eq!(&history_id, history);
                assert!(event > previous, "repeated or out-of-order event {event:?}");
                previous = event;
                let item = match record.payload {
                    SessionEventPayload::TurnChanged { .. } => continue,
                    SessionEventPayload::Item { item } => item,
                    other => panic!("unexpected plain exchange {other:?}"),
                };
                assert!(!known.contains_key(&item.id), "old item replayed");
                if assistant_reply(&item, "beforeafter") {
                    return event;
                }
            }
            FollowFrame::OpenText { item_id, .. } | FollowFrame::TextAddition { item_id, .. }
                if previous > after =>
            {
                assert!(!known.contains_key(&item_id), "old text replayed");
            }
            other => panic!("expected a new saved item or its live text, got {other:?}"),
        }
    }
}

/// Read the independent log through the third reply, including the turn boundaries.
async fn detached_events(
    stack: &V10Stack,
    history: &HistoryId,
    after: IssuedPosition,
    through: IssuedPosition,
) -> Vec<(u64, SessionEventPayload)> {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    use switchboard_session_log::{SESSION_LOG_FILE_NAME, SessionLogEventPayload as Saved};
    let path = stack.work_directory().join("c").join(SESSION_LOG_FILE_NAME);
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(path).read_only(true))
            .await
            .expect("read-only log");
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT event_number, body FROM session_events \
         WHERE history_id = ? AND event_number > ? AND event_number <= ? ORDER BY event_number",
    )
    .bind(history.as_str())
    .bind(i64::try_from(after.get()).expect("position"))
    .bind(i64::try_from(through.get()).expect("third reply"))
    .fetch_all(&mut db)
    .await
    .expect("saved events");
    db.close().await.expect("close reader");
    let mut items = Vec::new();
    let mut second_replies = 0;
    let mut third_replies = 0;
    for (number, body) in rows {
        let payload = serde_json::from_str::<Saved>(&body).expect("saved payload");
        eprintln!("detached {number} {}", payload.kind());
        match payload {
            Saved::ItemFinished { item } => {
                second_replies += usize::from(assistant_reply(&item, "after"));
                if assistant_reply(&item, "beforeafter") {
                    third_replies += 1;
                    assert_eq!(u64::try_from(number).expect("third reply"), through.get());
                }
                items.push((
                    u64::try_from(number).expect("number"),
                    SessionEventPayload::Item {
                        item: Box::new(item),
                    },
                ));
            }
            Saved::ItemOpened { item }
            | Saved::ItemCorrected { item }
            | Saved::ItemInterrupted { item } => items.push((
                u64::try_from(number).expect("number"),
                SessionEventPayload::Item {
                    item: Box::new(item),
                },
            )),
            Saved::TurnStarted { turn_id } => items.push((
                u64::try_from(number).expect("number"),
                SessionEventPayload::TurnChanged {
                    turn_id,
                    state: TurnState::Running,
                    outcome: None,
                },
            )),
            Saved::TurnEnded { turn_id, outcome } => items.push((
                u64::try_from(number).expect("number"),
                SessionEventPayload::TurnChanged {
                    turn_id,
                    state: TurnState::Ended,
                    outcome: (outcome == switchboard_session_log::TurnEndOutcome::Lost)
                        .then_some(TurnOutcome::Lost),
                },
            )),
            Saved::ApprovalWaitOpened { turn_id, .. }
            | Saved::ApprovalWaitClosed { turn_id, .. } => items.push((
                u64::try_from(number).expect("number"),
                SessionEventPayload::ApprovalsChanged { turn_id },
            )),
            Saved::Refilled { .. } => {}
            other => panic!("unexpected fixture event {other:?}"),
        }
    }
    assert_eq!(second_replies, 1, "exactly one finished second reply");
    assert_eq!(third_replies, 1, "exactly one finished third reply");
    items
}

#[tokio::test]
async fn reattaching_at_the_last_saved_position_resumes_without_repeat_or_loss() {
    use switchboard_session_payloads::{AssistantBody, ItemBody};
    let mut stack = V10Stack::start_live().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let target = create_live_session(&stack, "019f0000-0000-7000-8000-00000000f031").await;
    let address = stack.address_of(&String::from(target.session_id.clone()));
    let registered = async || {
        stack
            .central
            .host
            .list_registered_sessions_for_test(&stack.central.organization_id)
            .await
            .expect("registered sessions")
            .len()
    };
    let session_count = registered().await;
    let follow = |start| {
        serde_json::to_value(FollowRequest {
            address: address.clone(),
            start,
            max_bytes: limit(1 << 20),
            read_version: ReadContractVersion::SERVED,
        })
        .expect("follow request")
    };

    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000f032",
        "the earlier exchange",
    )
    .await;
    let mut stream = stack
        .reader
        .open_follow(&follow(FollowStart::BaselineAsOf { as_of: None }), &ticket)
        .await
        .expect("first follow");
    let FollowFrame::Baseline {
        history_id,
        as_of,
        items,
        ..
    } = next_checked_frame(&mut stream).await
    else {
        panic!("missing first baseline")
    };
    let mut earlier: BTreeMap<_, _> = items
        .into_iter()
        .map(|item| (item.id.clone(), item))
        .collect();
    let mut last_event = as_of;
    while !earlier
        .values()
        .any(|item| assistant_reply(item, "beforeafter"))
    {
        match next_checked_frame(&mut stream).await {
            FollowFrame::Event {
                position:
                    SessionPosition::SavedHistory {
                        history_id: current,
                        event,
                    },
                record,
                ..
            } => {
                assert_eq!(current, history_id);
                assert!(event > last_event);
                last_event = event;
                if let SessionEventPayload::Item { item } = record.payload {
                    earlier.insert(item.id.clone(), *item);
                }
            }
            FollowFrame::OpenText { .. } | FollowFrame::TextAddition { .. } => {}
            other => panic!("unexpected first follow frame {other:?}"),
        }
    }
    drop(stream);

    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000f033",
        TOOL_TURN_PROMPT,
    )
    .await;
    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000f034",
        "the third exchange",
    )
    .await;
    // Prompt settlement can precede publication. The third reply follows every
    // second-turn save, including a tool finish that may trail the second reply.
    let after_position = FollowStart::AfterPosition {
        position: SessionPosition::SavedHistory {
            history_id: history_id.clone(),
            event: last_event,
        },
    };
    let mut signal = stack
        .reader
        .open_follow(&follow(after_position.clone()), &ticket)
        .await
        .expect("wait for the third reply");
    let third = follow_through_plain_reply(&mut signal, &history_id, last_event, &earlier).await;
    drop(signal);
    let saved = detached_events(&stack, &history_id, last_event, third).await;
    let page_request = serde_json::to_value(PageRequest {
        address: address.clone(),
        selector: PageSelector::Newest,
        limit: limit(64),
        max_bytes: limit(1 << 20),
        read_version: ReadContractVersion::SERVED,
    })
    .expect("page request");
    let answer = stack
        .reader
        .call("session_read_page", &page_request, Some(&ticket))
        .await
        .expect("page while detached");
    let page = super::live_claude_haiku::checked_page(answer.structured());
    assert_eq!(page.history_id, history_id);
    assert!(page.as_of >= third);
    let later: Vec<_> = page
        .items
        .iter()
        .filter(|item| !earlier.contains_key(&item.id))
        .collect();
    assert!(later.iter().any(|item| assistant_reply(item, "before")));
    assert!(later.iter().any(|item| matches!(
        item.body,
        ItemBody::Assistant {
            body: AssistantBody::ToolCall { .. },
            ..
        }
    )));
    assert!(later.iter().any(|item| assistant_reply(item, "after")));
    assert_eq!(
        later
            .iter()
            .filter(|item| assistant_reply(item, "beforeafter"))
            .count(),
        1,
        "the detached page includes the third reply once"
    );

    let mut streams = Vec::new();
    for start in [
        after_position,
        FollowStart::AfterPage {
            history_id: history_id.clone(),
            as_of: last_event,
        },
    ] {
        let mut resumed = stack
            .reader
            .open_follow(&follow(start.clone()), &ticket)
            .await
            .expect("reattach");
        let mut previous = last_event;
        let mut replayed = BTreeMap::new();
        let mut numbers = Vec::new();
        for (expected_number, expected_payload) in &saved {
            let FollowFrame::Event {
                position:
                    SessionPosition::SavedHistory {
                        history_id: current,
                        event,
                    },
                record,
                ..
            } = next_checked_frame(&mut resumed).await
            else {
                panic!("expected a saved event without a new baseline");
            };
            assert_eq!(current, history_id);
            assert!(event > previous && event <= page.as_of);
            assert_eq!(event.get(), *expected_number);
            assert_eq!(&record.payload, expected_payload);
            if let SessionEventPayload::Item { item } = record.payload {
                assert!(!earlier.contains_key(&item.id), "first exchange repeated");
                replayed.insert(item.id.clone(), *item);
            }
            numbers.push(event.get());
            previous = event;
        }
        assert_eq!(replayed.len(), later.len());
        for item in &later {
            assert_eq!(replayed.get(&item.id), Some(*item), "final body and place");
        }
        eprintln!(
            "V10 resume {start:?}: event numbers {numbers:?}, {} final items",
            later.len()
        );
        streams.push(resumed);
    }
    // Keep both follows open past the last expected replay record, so a trailing
    // duplicate or a second baseline fails at the transition to live delivery.
    let mut known = earlier;
    for (_, payload) in saved {
        if let SessionEventPayload::Item { item } = payload {
            known.insert(item.id.clone(), *item);
        }
    }
    prompt(
        &stack,
        &target,
        "019f0000-0000-7000-8000-00000000f035",
        "the fourth exchange",
    )
    .await;
    let mut fourth_replies = Vec::new();
    for mut stream in streams {
        let fourth = follow_through_plain_reply(&mut stream, &history_id, third, &known).await;
        fourth_replies.push(fourth);
    }
    assert!(matches!(fourth_replies.as_slice(), [by_position, by_page] if by_position == by_page));
    eprintln!("V10 live fourth reply at {fourth_replies:?}");
    assert_eq!(
        registered().await,
        session_count,
        "reads created no session"
    );
    stack.stop().await;
}
