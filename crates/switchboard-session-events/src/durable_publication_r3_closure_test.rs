//! Independent Review R3 closure proofs (`G2`–`G4`):
//! - `G2`: rollback restores removed `AwaitedRouterEchoes` in original allocation order (`order`),
//!   preventing shared-prefix misbinding (`"cat"` then `"car"`).
//! - `G3`: running-turn projection replacement retains pending Router echo bindings and their
//!   target `PlacedBy::Router` items on the continuing turn, while idle rebase clears them.
//! - `G4`: `stage_owner_rebase` verifies incarnation + reads displacement atomically under inbox
//!   state lock after acquiring `SessionHistory`, so a stale held rebase cannot wipe a replacement
//!   owner's continuing local-handle item.

use session_event_model::{DraftItemBody, ItemFamily};
use switchboard_session_log::SessionLogEventPayload;
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, Item, ItemBody, UserBody,
};

use super::{
    baseline,
    closure::ClosureFixture,
    fixed_v7,
    recovery::{completed, drafted, finished, named, reply, saved_payload_kinds},
    review_r2::{assistant_texts, local, running_baseline},
    started,
};
use crate::{
    DurablePublicationOutcome, DurablePublisher, RouterUserMessage,
    owner_inbox::{HubHistoryAvailability, HubPublicationBaseline, HubPublicationStamp},
};

pub(super) async fn saved_finished_texts(fixture: &ClosureFixture) -> Vec<String> {
    fixture
        .read_events()
        .await
        .into_iter()
        .filter_map(|ev| match ev.record.payload {
            SessionLogEventPayload::ItemFinished { item } => match item.body {
                ItemBody::Assistant {
                    body: AssistantBody::Message { text },
                    ..
                } => Some(text.text().to_owned()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn user_body(text: &str) -> DraftItemBody {
    DraftItemBody::User(UserBody::Message {
        text: BoundedText::whole(text),
        sender: "owner".to_owned(),
        display_alias: None,
        body_ref: None,
    })
}

fn router_prompt(id: &str, turn: &str, text: &str) -> RouterUserMessage {
    RouterUserMessage {
        item_id: id.parse().expect("item id"),
        turn: turn.parse().expect("turn id"),
        text: BoundedText::whole(text),
        sender: "owner".to_owned(),
        display_alias: None,
        body_ref: None,
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
        echo_match_text: text.to_owned(),
    }
}

/// G2: rolling back a refused batch that consumed `"car"` restores `["cat", "car"]` in original
/// order so `"ca"` still binds to `"cat"` and `"car"` binds to `"car"` with zero duplicate rows.
#[tokio::test]
async fn g2_rollback_restores_awaited_router_echoes_in_original_order() {
    let fixture = ClosureFixture::new(300).await;
    fixture.rebase_and_start("turn-1").await;

    let placed_cat = fixture
        .hub
        .place_router_user_message_live(
            &fixture.session,
            router_prompt("019f0000-0000-7000-8000-00000000c001", "turn-1", "cat"),
        )
        .await
        .expect("place cat");
    let placed_car = fixture
        .hub
        .place_router_user_message_live(
            &fixture.session,
            router_prompt("019f0000-0000-7000-8000-00000000c002", "turn-1", "car"),
        )
        .await
        .expect("place car");

    // Stage an echo of "car" together with an invalid turn end -> log refusal -> rollback.
    let refused_corr = named(ItemFamily::UserMessage, "echo-car-refused");
    let refused = fixture
        .publisher
        .publish_commit(
            fixture.stamp(3),
            vec![
                drafted(&refused_corr, user_body("car")),
                finished("wrong-turn"),
            ],
            0,
        )
        .await;
    assert_eq!(refused, DurablePublicationOutcome::NotShown);
    assert_eq!(fixture.publisher.saves().status().lost, 1);

    // Now send first chunk "ca" (must bind to "cat", NOT "car") followed by full echo "car".
    let corr_cat = named(ItemFamily::UserMessage, "echo-cat");
    let corr_car = named(ItemFamily::UserMessage, "echo-car");
    fixture
        .commit_applied(
            3,
            vec![
                drafted(&corr_cat, user_body("ca")),
                drafted(&corr_cat, user_body("cat")),
                drafted(&corr_car, user_body("car")),
                finished("turn-1"),
            ],
        )
        .await;

    assert_eq!(
        fixture
            .hub
            .typed_item_correlation_live(&fixture.session, &placed_cat.id)
            .await
            .expect("cat correlation"),
        Some(corr_cat),
        "first prefix chunk 'ca' must bind to older prompt 'cat'"
    );
    assert_eq!(
        fixture
            .hub
            .typed_item_correlation_live(&fixture.session, &placed_car.id)
            .await
            .expect("car correlation"),
        Some(corr_car),
        "full echo 'car' must bind to prompt 'car'"
    );
    assert_eq!(
        saved_payload_kinds(&fixture.writer, &fixture.key).await,
        ["turnStarted", "turnEnded"],
        "zero duplicate agent user rows may be saved in SQLite"
    );
    fixture.assert_idle_no_open_parts().await;
}

/// G3: running-turn projection replacement retains pending Router echo bindings and their target
/// Router items on the continuing turn, while an idle rebase clears awaited echoes cleanly.
#[tokio::test]
async fn g3_running_rebase_retains_pending_router_echo_while_idle_rebase_clears_it() {
    let fixture = ClosureFixture::new(310).await;
    fixture.rebase_and_start("turn-1").await;

    let prompt_hello = router_prompt("019f0000-0000-7000-8000-00000000c101", "turn-1", "hello");
    let placed = fixture
        .hub
        .place_router_user_message_live(&fixture.session, prompt_hello.clone())
        .await
        .expect("place hello");
    let placed_item = Item {
        id: placed.id.clone(),
        turn: Some(prompt_hello.turn.clone()),
        order: placed.order,
        first_seen_at_ms: placed.first_seen_at_ms,
        body: ItemBody::User {
            body: UserBody::Message {
                text: prompt_hello.text.clone(),
                sender: prompt_hello.sender.clone(),
                display_alias: prompt_hello.display_alias.clone(),
                body_ref: prompt_hello.body_ref.clone(),
            },
        },
    };
    let committed = fixture
        .writer
        .commit_events(
            fixture.key.clone(),
            None,
            vec![
                fixture
                    .writer
                    .new_event(SessionLogEventPayload::ItemFinished {
                        item: placed_item.clone(),
                    }),
            ],
        )
        .await
        .expect("persist canonical Router prompt");
    assert_eq!(committed.events.len(), 1);

    // Displace the owner (setting `displaced_projection = true`) and rebase while turn-1 runs.
    let new_inc = fixed_v7(319);
    fixture
        .inbox
        .install_incarnation(Some(fixture.incarnation), new_inc)
        .expect("replace incarnation");
    let new_pub =
        DurablePublisher::for_hub_session(&fixture.hub, &fixture.session, fixture.inbox.clone());
    let new_stamp = |seq| HubPublicationStamp {
        incarnation: new_inc,
        sequence: seq,
    };
    assert_eq!(
        new_pub
            .publish_rebase(new_stamp(1), running_baseline("turn-1"))
            .await,
        DurablePublicationOutcome::Shown
    );

    let corr_hello = named(ItemFamily::UserMessage, "echo-hello");
    assert_eq!(
        new_pub
            .publish_commit(
                new_stamp(2),
                vec![
                    drafted(&corr_hello, user_body("he")),
                    drafted(&corr_hello, user_body("hello")),
                    finished("turn-1"),
                ],
                0,
            )
            .await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        fixture
            .hub
            .typed_item_correlation_live(&fixture.session, &placed.id)
            .await
            .expect("hello correlation"),
        Some(corr_hello),
        "echo after running-turn rebase must bind to the Router's original item"
    );
    assert_eq!(
        saved_payload_kinds(&fixture.writer, &fixture.key).await,
        ["turnStarted", "itemFinished", "turnEnded"],
        "only the canonical Router prompt row may be saved for turn-1; zero second agent user row"
    );
    let turn1_finished: Vec<_> = fixture
        .read_events()
        .await
        .into_iter()
        .filter_map(|ev| match ev.record.payload {
            SessionLogEventPayload::ItemFinished { item } => Some(item),
            _ => None,
        })
        .collect();
    let [saved_hello] = turn1_finished.as_slice() else {
        panic!(
            "expected exactly 1 ItemFinished row for turn-1, found {}",
            turn1_finished.len()
        );
    };
    assert_eq!(saved_hello.id, placed.id);
    assert_eq!(saved_hello.order, placed.order);
    assert_eq!(saved_hello.turn, placed_item.turn);
    assert_eq!(
        saved_hello.turn.as_ref().map(|turn| turn.as_str()),
        Some("turn-1")
    );
    assert!(
        matches!(
            &saved_hello.body,
            ItemBody::User {
                body: UserBody::Message { text, .. }
            } if text.text() == "hello"
        ),
        "saved turn-1 item must remain the canonical 'hello' Router prompt: {saved_hello:?}"
    );

    // Non-running rebase (`turn_running: false`) must clear awaited echoes on its own (without
    // a preceding `TurnEnded`), so a subsequent agent user item `"bye"` is NOT bound to it.
    assert_eq!(
        new_pub
            .publish_commit(new_stamp(3), vec![started("turn-2")], 0)
            .await,
        DurablePublicationOutcome::Shown
    );
    let placed_bye = fixture
        .hub
        .place_router_user_message_live(
            &fixture.session,
            router_prompt("019f0000-0000-7000-8000-00000000c102", "turn-2", "bye"),
        )
        .await
        .expect("place bye");
    assert_eq!(
        new_pub
            .publish_rebase(
                new_stamp(4),
                HubPublicationBaseline {
                    turn_running: false,
                    history: HubHistoryAvailability::Unavailable,
                    ..baseline()
                },
            )
            .await,
        DurablePublicationOutcome::Shown
    );
    let corr_agent_bye = named(ItemFamily::UserMessage, "agent-bye");
    assert_eq!(
        new_pub
            .publish_commit(
                new_stamp(5),
                vec![
                    drafted(&corr_agent_bye, user_body("bye")),
                    completed(&corr_agent_bye),
                    finished("turn-2"),
                ],
                0,
            )
            .await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        fixture
            .hub
            .typed_item_correlation_live(&fixture.session, &placed_bye.id)
            .await
            .expect("cleared bye correlation"),
        None,
        "idle rebase must clear prior awaited echoes"
    );
    assert_eq!(
        saved_payload_kinds(&fixture.writer, &fixture.key).await,
        [
            "turnStarted",
            "itemFinished",
            "turnEnded",
            "turnStarted",
            "itemFinished",
            "turnEnded",
        ],
        "after idle rebase clears awaited echoes, fresh agent user items save normally"
    );
    let all_finished: Vec<_> = fixture
        .read_events()
        .await
        .into_iter()
        .filter_map(|ev| match ev.record.payload {
            SessionLogEventPayload::ItemFinished { item } => Some(item),
            _ => None,
        })
        .collect();
    let [final_hello, final_agent_bye] = all_finished.as_slice() else {
        panic!(
            "expected exactly 2 ItemFinished rows total, found {}",
            all_finished.len()
        );
    };
    assert_eq!(final_hello.id, placed.id);
    assert_eq!(final_hello.order, placed.order);
    assert_eq!(
        final_hello.turn.as_ref().map(|turn| turn.as_str()),
        Some("turn-1")
    );
    assert_ne!(final_agent_bye.id, placed_bye.id);
    assert_ne!(
        final_agent_bye.turn.as_ref().map(|turn| turn.as_str()),
        Some("turn-1")
    );
    assert!(
        matches!(
            &final_agent_bye.body,
            ItemBody::User {
                body: UserBody::Message { text, .. }
            } if text.text() == "bye"
        ),
        "second ItemFinished row must be the fresh agent 'bye' item: {final_agent_bye:?}"
    );
    fixture.assert_idle_no_open_parts().await;
}

/// G4: a stale old-owner idle rebase already waiting on `SessionHistory` when a replacement
/// incarnation installs must fail closed atomically without clearing an open local-handle item.
#[tokio::test]
async fn g4_held_stale_rebase_cannot_clear_local_item_after_owner_replacement() {
    let fixture = ClosureFixture::new(320).await;
    fixture.rebase_and_start("turn-1").await;

    let local_corr = local(ItemFamily::AgentMessage, 77);
    fixture
        .commit_applied(3, vec![drafted(&local_corr, reply("part-1"))])
        .await;
    let initial_events = fixture.read_events().await;
    let SessionLogEventPayload::ItemOpened { item: initial } = &initial_events[1].record.payload
    else {
        panic!("expected initial ItemOpened");
    };
    let (id0, order0) = (initial.id.clone(), initial.order);

    // Hold `SessionHistory`, let old owner's idle rebase pass the queue check and block on lock.
    let held_history = fixture
        .hub
        .hold_history_for_test(fixture.session.clone())
        .await;
    let old_rebase = tokio::spawn(
        fixture
            .publisher
            .publish_rebase(fixture.stamp(4), baseline()),
    );
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }

    // Install replacement incarnation (`displaced_projection = true`) and queue continuing rebase
    // + continuation draft + completion of the same local handle.
    let new_inc = fixed_v7(329);
    fixture
        .inbox
        .install_incarnation(Some(fixture.incarnation), new_inc)
        .expect("replace incarnation");
    let new_pub =
        DurablePublisher::for_hub_session(&fixture.hub, &fixture.session, fixture.inbox.clone());
    let new_stamp = |seq| HubPublicationStamp {
        incarnation: new_inc,
        sequence: seq,
    };
    let new_rebase = tokio::spawn(new_pub.publish_rebase(new_stamp(1), running_baseline("turn-1")));
    let new_cont = tokio::spawn(new_pub.publish_commit(
        new_stamp(2),
        vec![
            drafted(&local_corr, reply("part-1+2")),
            completed(&local_corr),
        ],
        0,
    ));
    drop(held_history);

    assert_eq!(
        old_rebase.await.expect("old rebase"),
        DurablePublicationOutcome::NotShown
    );
    assert_eq!(
        new_rebase.await.expect("new rebase"),
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        new_cont.await.expect("new continuation"),
        DurablePublicationOutcome::Shown
    );

    let events = fixture.read_events().await;
    assert_eq!(
        saved_payload_kinds(&fixture.writer, &fixture.key).await,
        ["turnStarted", "itemOpened", "itemFinished"]
    );
    let SessionLogEventPayload::ItemFinished { item: finished } = &events[2].record.payload else {
        panic!("expected ItemFinished at index 2");
    };
    assert_eq!(finished.id, id0, "stale rebase must not clear local id0");
    assert_eq!(finished.order, order0, "stale rebase must not shift order0");
    assert_eq!(finished.turn.as_ref().map(|t| t.as_str()), Some("turn-1"));
    assert_eq!(assistant_texts(&fixture).await, ["part-1+2"]);
    fixture.assert_idle_no_open_parts().await;
}
