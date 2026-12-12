//! DEL-12 on a V10 stack: the items of a real ACP turn, told by the live agent at
//! `claude-local`, go through the production session owner, durable publisher and session log
//! to a reader that follows from before the turn, to a page and to a search, each item under
//! one id and saved once.
//!
//! A message the follower sees opened carries its text as live text: the stack's injected
//! clock never moves, so the read service sends an item's waiting text just before its finish,
//! and that text rebuilds exactly the body the finish saves.

use std::collections::BTreeMap;

use serde_json::Value;
use switchboard_session_calls::{
    FollowRequest, FollowStart, PageRequest, PageSelector, ReadContractVersion, SearchRequest,
    SearchSelector,
};

use super::live_session::{create_live_session, prompt};
use super::read_client::ticket_credential;
use super::stack::V10Stack;

/// The agent's lifecycle profile answers this prompt with a message, a finished tool call and
/// a second message, then ends the turn.
const TOOL_TURN_PROMPT: &str = "semantic-error";

fn limit(value: u32) -> std::num::NonZeroU32 {
    std::num::NonZeroU32::new(value).expect("positive")
}

/// The id of an item frame's item, with the item, when `message` is one.
fn item_frame(message: &Value) -> Option<(String, Value)> {
    let frame = &message["params"]["frame"];
    let item = &frame["record"]["payload"]["item"];
    (frame["kind"] == "event" && frame["record"]["payload"]["kind"] == "item").then(|| {
        (
            item["id"].as_str().unwrap_or_default().to_owned(),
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
        read_version: ReadContractVersion::FIRST,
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
        .expect("baseline items");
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
        if let Some((id, item)) = item_frame(&message) {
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
    let mut followed: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut told: BTreeMap<String, String> = BTreeMap::new();
    let mut saw_final_reply = false;
    while !saw_final_reply {
        let message = follow
            .next_message()
            .await
            .expect("frame read")
            .expect("the follow stays open");
        if let Some((id, item)) = item_frame(&message) {
            if item["body"]["body"]["kind"] == "message"
                && item["body"]["body"]["text"]["text"] == "after"
            {
                saw_final_reply = true;
            }
            followed.entry(id).or_default().push(item);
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
        read_version: ReadContractVersion::FIRST,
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
        read_version: ReadContractVersion::FIRST,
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
        let bodies = followed
            .get(*id)
            .unwrap_or_else(|| panic!("follower missed saved item {id}: {followed:?}"));
        assert_eq!(
            bodies.last(),
            Some(*item),
            "the follower's final body matches the page: {bodies:?} {item}"
        );
        assert!(
            bodies.len() <= 2,
            "an item is opened at most once and finished once: {bodies:?}"
        );
        assert!(
            bodies.iter().all(|body| body["order"] == item["order"]),
            "the follower and the page place the item alike: {bodies:?} {item}"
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
        let bodies = &followed[id];
        assert_eq!(
            message_text(&bodies[0]),
            Value::from(""),
            "the opening saves no streamed text: {bodies:?}"
        );
        assert_eq!(
            told.get(id).map(|text| Value::from(text.as_str())),
            Some(message_text(&bodies[1])),
            "the live text rebuilds exactly the finished body"
        );
    }
    let hit_ids: Vec<&str> = search["body"]["hits"]
        .as_array()
        .expect("search hits")
        .iter()
        .filter_map(|hit| hit["hit"]["itemId"].as_str())
        .collect();
    assert!(
        !hit_ids.is_empty() && hit_ids.iter().all(|id| paged.contains_key(*id)),
        "the reply is found under the id the page holds: {search}"
    );
    stack.stop().await;
}
