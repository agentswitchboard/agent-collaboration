//! Lead rulings B1 and B2 at the agent port. The user message a prompt becomes is handed to the
//! agent port field for field, and the log keeps exactly that item at the place the port
//! answered. The agent is told the sender: the local owner only when admitted without a ticket,
//! and any ticket holder as the person they are, never as the owner.

use switchboard_session_calls::CommandEnding;
use switchboard_session_command_service::CommandSender;
use switchboard_session_log::{CommandEvent, SessionLogEventPayload};
use switchboard_session_payloads::{FirstSeenAtMs, Item, ItemBody, ItemId, ItemOrder, UserBody};
use workspace_ids::RequestId;

use crate::support::command_rig::{Rig, TestSession, auto, driver, local_owner, person, workspace};

/// The user item the log saved for `request_id`.
async fn saved_user_item(rig: &Rig, session: &TestSession, request_id: &RequestId) -> Item {
    rig.writer
        .request_events(&session.key, request_id.as_str())
        .await
        .expect("request events")
        .into_iter()
        .find_map(|event| match event.record.payload {
            SessionLogEventPayload::ItemFinished { item } => Some(item),
            _ => None,
        })
        .expect("the user message was saved")
}

#[tokio::test]
async fn the_log_keeps_the_user_message_the_port_was_handed_at_the_place_it_answered() {
    let rig = Rig::open().await;
    let session = rig.add_session("message", Some(&workspace(1))).await;
    let id = rig.new_request_id();

    let started = rig
        .ending(
            &driver(person(2), &workspace(1)),
            rig.command(&session, &id, auto("check the build")),
        )
        .await;
    let handed = rig.agent.prompt_for(&id).expect("the agent was handed it");
    let saved = saved_user_item(&rig, &session, &id).await;

    let CommandEnding::Started { item_id, .. } = started else {
        panic!("expected a start, got {started:?}");
    };
    assert_eq!(saved.id, item_id);
    assert_eq!(saved.id, handed.item_id);
    assert_eq!(
        saved.order,
        ItemOrder::from(1),
        "the place the port answered (the made-up agent's first)"
    );
    assert_eq!(saved.first_seen_at_ms, handed.user_message.first_seen_at_ms);
    assert_eq!(
        saved.body,
        ItemBody::User {
            body: UserBody::Message {
                text: handed.user_message.text,
                sender: handed.user_message.sender,
                display_alias: handed.user_message.display_alias,
                body_ref: handed.user_message.body_ref,
            },
        }
    );
}

/// Oracle: R25, M12 — when the hub answers another id for the user message (the agent's echo
/// was placed first and keeps its id and first sight), the log saves the message, its placement
/// and the prompt's answer under the hub's id and first sight, never the ones the prompt was
/// handed.
#[tokio::test]
async fn the_log_keeps_the_user_message_under_the_id_the_hub_answered() {
    // Arrange
    let rig = Rig::open().await;
    let session = rig.add_session("echoed", Some(&workspace(1))).await;
    let id = rig.new_request_id();
    let hub_id: ItemId = "01a22cde-9655-7901-9dfd-3bd58f3b40e1"
        .parse()
        .expect("item id");
    let echo_first_seen = FirstSeenAtMs::try_from(7_u64).expect("first sight");
    rig.agent.answer_echo_once(hub_id.clone(), echo_first_seen);

    // Act
    let started = rig
        .ending(
            &driver(person(2), &workspace(1)),
            rig.command(&session, &id, auto("echoed before it was placed")),
        )
        .await;

    // Assert
    let handed = rig.agent.prompt_for(&id).expect("the agent was handed it");
    assert_ne!(handed.item_id, hub_id);
    assert_ne!(handed.user_message.first_seen_at_ms, echo_first_seen);
    let CommandEnding::Started { item_id, .. } = started else {
        panic!("expected a start, got {started:?}");
    };
    assert_eq!(item_id, hub_id, "the answer names the hub's id");
    let saved = saved_user_item(&rig, &session, &id).await;
    assert_eq!(saved.id, hub_id);
    assert_eq!(
        saved.first_seen_at_ms, echo_first_seen,
        "the log keeps the first sight the hub kept for the echo"
    );
    let placed_ids = rig
        .writer
        .request_events(&session.key, id.as_str())
        .await
        .expect("request events")
        .into_iter()
        .filter_map(|event| match event.record.payload {
            SessionLogEventPayload::Command {
                command: CommandEvent::Placed { item_id, .. },
            } => Some(item_id),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(placed_ids, [hub_id]);
}

#[tokio::test]
async fn the_agent_is_told_the_owner_only_for_the_local_owner_and_a_person_otherwise() {
    let rig = Rig::open().await;
    let local = rig.add_session("local-only", None).await;
    let shared = rig.add_session("shared", Some(&workspace(1))).await;
    let from_owner = rig.new_request_id();
    let from_person = rig.new_request_id();

    rig.ending(
        &local_owner(person(1)),
        rig.command(&local, &from_owner, auto("from the owner")),
    )
    .await;
    rig.agent.end_turn();
    rig.ending(
        &driver(person(2), &workspace(1)),
        rig.command(&shared, &from_person, auto("from a person")),
    )
    .await;

    assert_eq!(
        rig.agent
            .prompt_for(&from_owner)
            .map(|prompt| prompt.sender),
        Some(CommandSender::LocalOwner)
    );
    assert_eq!(
        rig.agent
            .prompt_for(&from_person)
            .map(|prompt| prompt.sender),
        Some(CommandSender::Person(person(2))),
        "a ticket holder is never shown to the agent as the owner"
    );
}

#[path = "rebuilt_echo.rs"]
mod rebuilt_echo;
