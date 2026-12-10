//! B1: the Router's own user message takes its place from the view's one count, and the
//! agent's echo of it is bound to that place rather than placed again.

use collaboration_contracts::SessionEventHubError;
use session_event_model::{
    DraftItemBody, InputId, ItemFamily, SessionEvent, TurnLostReason, TurnOutcome, TypedItemFact,
};
use switchboard_session_payloads::{
    BoundedText, DecimalCount, FirstSeenAtMs, Item, ItemBody, ItemId, ItemOrder, LargeBodyRef,
    TurnId, UserBody,
};
use tokio::sync::broadcast;
use uuid::Uuid;

use super::super::RouterUserMessage;
use super::{HubStand, TypedItemChange, TypedItemView, group_of, message_body, named};

fn new_turn() -> TurnId {
    Uuid::now_v7().to_string().parse().expect("turn id")
}

fn new_item_id() -> ItemId {
    Uuid::now_v7().to_string().parse().expect("item id")
}

fn start_turn(view: &mut TypedItemView, turn: &TurnId) {
    view.observe_event(&SessionEvent::TurnStarted {
        turn_id: turn.as_str().to_owned(),
        input_id: InputId::generate(),
    });
}

fn end_turn(view: &mut TypedItemView, turn: &TurnId) {
    view.observe_event(&SessionEvent::TurnEnded {
        turn_id: turn.as_str().to_owned(),
        outcome: TurnOutcome::Lost {
            reason: TurnLostReason::EndNotObservable,
        },
    });
}

fn router_message(turn: &TurnId, text: &str) -> RouterUserMessage {
    RouterUserMessage {
        item_id: new_item_id(),
        turn: turn.clone(),
        text: BoundedText::whole(text),
        sender: "owner".to_owned(),
        display_alias: Some("row-7".to_owned()),
        body_ref: Some(LargeBodyRef {
            blob_id: Uuid::now_v7().to_string().parse().expect("blob id"),
            media_type: "text/plain".to_owned(),
            name: "prompt.txt".to_owned(),
            full_bytes: DecimalCount::from(11_u64),
            sha256_hex: "a".repeat(64).parse().expect("digest"),
            part_order: 0,
        }),
        first_seen_at_ms: FirstSeenAtMs::try_from(42_u64).expect("first seen"),
    }
}

fn echo_body(text: &str) -> DraftItemBody {
    DraftItemBody::User(UserBody::Message {
        text: BoundedText::whole(text),
        sender: String::new(),
        display_alias: None,
        body_ref: None,
    })
}

fn draft(
    view: &mut TypedItemView,
    correlation: &session_event_model::ItemCorrelation,
    body: DraftItemBody,
) {
    view.apply(
        TypedItemFact::Drafted {
            correlation: correlation.clone(),
            body,
        },
        7,
    )
    .expect("drafted");
}

fn drain(receiver: &mut broadcast::Receiver<TypedItemChange>) -> Vec<TypedItemChange> {
    std::iter::from_fn(|| receiver.try_recv().ok()).collect()
}

fn orders(items: &[Item]) -> Vec<u64> {
    items.iter().map(|item| item.order.get()).collect()
}

fn user_text(item: &Item) -> &str {
    match &item.body {
        ItemBody::User {
            body: UserBody::Message { text, .. },
        } => text.text(),
        other => panic!("expected a user message, found {other:?}"),
    }
}

/// The Router's message takes the next place from the same count as the agent's items, and
/// closes the open group: an agent item after it opens a new group at a later place.
#[test]
fn a_router_message_takes_its_place_between_agent_items() {
    // Arrange
    let mut view = TypedItemView::new(16);
    let turn = new_turn();
    start_turn(&mut view, &turn);
    draft(
        &mut view,
        &named(ItemFamily::AgentMessage, "before"),
        message_body("first"),
    );
    let mut changes = view.attach(0).receiver;
    let message = router_message(&turn, "steer this way");
    let router_id = message.item_id.clone();

    // Act
    let placed_at = view
        .place_router_user_message(message)
        .expect("router message placed");
    draft(
        &mut view,
        &named(ItemFamily::AgentMessage, "after"),
        message_body("second"),
    );

    // Assert: group 0 and item 1 before; the Router's message at 2; group 3 and item 4 after.
    assert_eq!(placed_at, ItemOrder::from(2));
    let items = view.snapshot(0).items;
    assert_eq!(orders(&items), [1, 2, 4]);
    assert_eq!(items[1].id, router_id);
    assert_eq!(items[1].turn.as_ref(), Some(&turn));
    assert_eq!(group_of(&items[0]).order, ItemOrder::from(0));
    assert_eq!(group_of(&items[2]).order, ItemOrder::from(3));
    let changes = drain(&mut changes);
    assert_eq!(
        changes.len(),
        3,
        "placed, completed, then the agent item: {changes:?}"
    );
    assert_eq!(changes[0], TypedItemChange::Placed(items[1].clone()));
    assert_eq!(changes[1], TypedItemChange::Completed(router_id));
    assert!(
        matches!(&changes[2], TypedItemChange::Placed(after) if after.order == ItemOrder::from(4))
    );
}

/// The agent's streamed echo of the Router's message is bound to the Router's item: one user
/// item stays, with the Router's id, place and fields, and no change places it again.
#[test]
fn the_agents_echo_binds_to_the_router_message() {
    // Arrange
    let mut view = TypedItemView::new(16);
    let turn = new_turn();
    start_turn(&mut view, &turn);
    view.place_router_user_message(router_message(&turn, "hello world"))
        .expect("router message placed");
    let placed = view.snapshot(0).items;
    let mut changes = view.attach(0).receiver;
    let echo = named(ItemFamily::UserMessage, "agent-user-1");

    // Act: the first chunk, the whole echo, its completion, then the agent's reply.
    draft(&mut view, &echo, echo_body("hello"));
    draft(
        &mut view,
        &echo,
        echo_body("hello world, as the agent saw it"),
    );
    view.apply(
        TypedItemFact::Completed {
            correlation: echo.clone(),
        },
        8,
    )
    .expect("completed");
    draft(
        &mut view,
        &named(ItemFamily::AgentMessage, "reply"),
        message_body("hi"),
    );

    // Assert
    let items = view.snapshot(0).items;
    let users = items
        .iter()
        .filter(|item| matches!(item.body, ItemBody::User { .. }))
        .collect::<Vec<_>>();
    assert_eq!(users, [&placed[0]], "the Router's item is kept whole");
    assert_eq!(user_text(users[0]), "hello world");
    assert_eq!(
        orders(&items),
        [0, 2],
        "the reply's group is 1, the reply 2"
    );
    assert_eq!(view.correlation_of(&placed[0].id), Some(echo));
    let changes = drain(&mut changes);
    assert_eq!(changes.len(), 1, "only the reply is placed: {changes:?}");
    assert!(
        matches!(&changes[0], TypedItemChange::Placed(reply) if reply.order == ItemOrder::from(2))
    );
}

/// An echo whose text is not the Router's message, and an echo on a later turn after the
/// turn's end stopped awaiting it, are the agent's own items at their own places.
#[test]
fn an_unmatched_or_late_echo_places_its_own_item() {
    // Arrange
    let mut view = TypedItemView::new(16);
    let (first_turn, second_turn) = (new_turn(), new_turn());
    start_turn(&mut view, &first_turn);
    let message = router_message(&first_turn, "ship it");
    let router_id = message.item_id.clone();
    view.place_router_user_message(message)
        .expect("router message placed");

    // Act
    draft(
        &mut view,
        &named(ItemFamily::UserMessage, "other"),
        echo_body("something else"),
    );
    end_turn(&mut view, &first_turn);
    start_turn(&mut view, &second_turn);
    draft(
        &mut view,
        &named(ItemFamily::UserMessage, "late"),
        echo_body("ship it"),
    );

    // Assert
    let items = view.snapshot(0).items;
    assert_eq!(orders(&items), [0, 1, 2]);
    assert_eq!(
        items.iter().map(user_text).collect::<Vec<_>>(),
        ["ship it", "something else", "ship it"]
    );
    assert_eq!(items[0].id, router_id);
    assert_ne!(items[1].id, router_id);
    assert_ne!(items[2].id, router_id);
    assert_ne!(items[1].id, items[2].id);
    assert_eq!(items[1].turn.as_ref(), Some(&first_turn));
    assert_eq!(items[2].turn.as_ref(), Some(&second_turn));
}

/// The hub places the Router's message under the session's lock, refuses a second place for
/// the same id, and refuses a session it does not hold.
#[tokio::test]
async fn the_hub_places_a_router_message_once() {
    // Arrange
    let stand = HubStand::start().await;
    let turn = new_turn();
    let message = router_message(&turn, "from the hub");
    let unknown_session: message_board::SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": Uuid::now_v7(), "endpointId": "claude-local"},
        "sessionId": Uuid::now_v7(),
    }))
    .expect("session");

    // Act
    let placed_at = stand
        .hub
        .place_router_user_message(&stand.session, message.clone())
        .await;
    let placed_again = stand
        .hub
        .place_router_user_message(&stand.session, message.clone())
        .await;
    let unknown = stand
        .hub
        .place_router_user_message(&unknown_session, message.clone())
        .await;

    // Assert
    assert_eq!(placed_at.expect("placed"), ItemOrder::from(0));
    assert!(matches!(
        placed_again,
        Err(SessionEventHubError::Unavailable)
    ));
    assert!(matches!(
        unknown,
        Err(SessionEventHubError::SessionNotFound)
    ));
    let snapshot = stand
        .hub
        .typed_items_snapshot(stand.session.clone())
        .await
        .expect("snapshot");
    let [only] = snapshot.items.as_slice() else {
        panic!("expected one item, got {:?}", snapshot.items);
    };
    assert_eq!(
        (&only.id, only.order, user_text(only)),
        (&message.item_id, ItemOrder::from(0), "from the hub")
    );
}
