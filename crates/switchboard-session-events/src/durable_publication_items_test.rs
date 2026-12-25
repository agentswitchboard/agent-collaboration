//! DEL-12 through the durable publisher: typed items reach the session log under the ids and
//! places the typed view gave them, their text reaches live readers, a replayed or
//! Router-placed item is never saved here, and an item of a batch the log did not save is
//! never shown (R47).

use session_event_model::{
    DraftItemBody, ItemCorrelation, ItemFamily, SessionEvent, SourceItemKey, StopReason,
    TurnOutcome, TypedItemFact,
};
use switchboard_session_log::{PlaceWindow, SearchReadScope, SessionLogEventPayload};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, Item, ItemBody, ToolAction, ToolCall, ToolKind,
    ToolState, UserBody,
};

use super::{
    Fixture, baseline, closure::ClosureFixture, durable_numbers, ended, fixture, last_applied,
    log_key, publisher, review_r2::running_baseline, saved_numbers, stamp, started,
};
use crate::{
    DurablePublicationOutcome, RouterUserMessage, SessionLiveChange, TypedItemChange,
    owner_inbox::HubPublicationFact,
};

fn named(family: ItemFamily, name: &str) -> ItemCorrelation {
    ItemCorrelation {
        family,
        source_key: SourceItemKey::AgentNamed(name.to_owned()),
    }
}

fn drafted(correlation: &ItemCorrelation, body: DraftItemBody) -> HubPublicationFact {
    HubPublicationFact::Item(TypedItemFact::Drafted {
        correlation: correlation.clone(),
        body,
    })
}

fn completed(correlation: &ItemCorrelation) -> HubPublicationFact {
    HubPublicationFact::Item(TypedItemFact::Completed {
        correlation: correlation.clone(),
    })
}

fn reply(text: &str) -> DraftItemBody {
    DraftItemBody::Assistant(AssistantBody::Message {
        text: BoundedText::whole(text),
    })
}

fn user(text: &str) -> DraftItemBody {
    DraftItemBody::User(UserBody::Message {
        text: BoundedText::whole(text),
        sender: String::new(),
        display_alias: None,
        body_ref: None,
    })
}

fn finished(turn: &str) -> HubPublicationFact {
    HubPublicationFact::Event(SessionEvent::TurnEnded {
        turn_id: turn.to_owned(),
        outcome: TurnOutcome::Ended {
            stop_reason: StopReason::EndTurn,
            local_cause: None,
        },
    })
}

/// Every saved item event in the log, in order, as `(kind, item id, place)`.
async fn saved_item_events(fixture: &Fixture) -> Vec<(&'static str, String, u64)> {
    let Some(head) = fixture.writer.head(&log_key()).await.expect("head") else {
        return Vec::new();
    };
    fixture
        .writer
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

fn text_of(item: &Item) -> &str {
    match &item.body {
        ItemBody::Assistant {
            body: AssistantBody::Message { text },
            ..
        }
        | ItemBody::User {
            body: UserBody::Message { text, .. },
        } => text.text(),
        _ => "",
    }
}

#[tokio::test]
async fn a_streamed_reply_reaches_the_log_and_live_readers_under_the_views_own_id_and_place() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    let message = named(ItemFamily::AgentMessage, "msg-1");
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    let first = publisher
        .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
        .await;
    let mut live = fixture
        .writer
        .capture_head_and_subscribe(&log_key())
        .await
        .expect("join")
        .expect("the session has a log");

    let outcomes = [
        publisher
            .publish_commit(stamp(&fixture, 3), vec![drafted(&message, reply("Hel"))], 0)
            .await,
        publisher
            .publish_commit(
                stamp(&fixture, 4),
                vec![drafted(&message, reply("Hello world"))],
                0,
            )
            .await,
        publisher
            .publish_commit(
                stamp(&fixture, 5),
                vec![completed(&message), finished("turn-1")],
                0,
            )
            .await,
    ];
    let mut changes = Vec::new();
    while let Ok(change) = live.changes.try_recv() {
        changes.push(change);
    }
    let shown = fixture
        .hub
        .typed_items_snapshot_live(&fixture.session)
        .await
        .expect("typed items");
    let head = fixture
        .writer
        .head(&log_key())
        .await
        .expect("head")
        .expect("log");
    let saved_items = fixture
        .writer
        .items_as_of(
            &head.history_id,
            switchboard_session_log::ItemCut {
                event_number: head.newest_event_number,
                last_item_place: head.last_item_place,
            },
            PlaceWindow::Older {
                before: None,
                limit: 10,
            },
        )
        .await
        .expect("saved items");
    let hits = fixture
        .writer
        .search("world", &SearchReadScope::ThisMachine, 10)
        .await
        .expect("search");

    assert_eq!(first, DurablePublicationOutcome::Shown);
    assert_eq!(outcomes, [DurablePublicationOutcome::Shown; 3]);
    let [shown_item] = shown.items.as_slice() else {
        panic!("one item is shown: {:?}", shown.items);
    };
    let id = shown_item.id.as_str().to_owned();
    let place = shown_item.order.get();
    assert_eq!(
        saved_item_events(&fixture).await,
        [
            ("opened", id.clone(), place),
            ("finished", id.clone(), place)
        ],
        "the log saved the view's own id and place, opened once and finished once"
    );
    let kinds: Vec<String> = changes
        .iter()
        .map(|change| match change {
            SessionLiveChange::Saved(event) => format!("saved {}", event.record.payload.kind()),
            SessionLiveChange::PartRevision { part_revision, .. } => {
                format!("revision {part_revision}")
            }
            SessionLiveChange::TextAdded(addition) => {
                format!("text {} {}", addition.from_byte, addition.text)
            }
            SessionLiveChange::PartClosed { .. } => "closed".to_owned(),
            SessionLiveChange::HistoryReplaced { .. } => "replaced".to_owned(),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "saved itemOpened",
            "revision 1",
            "text 0 Hel",
            "text 3 lo world",
            "saved itemFinished",
            "closed",
            "saved turnEnded",
        ],
        "a live reader sees the opening, the text once, then the finish before the turn's end"
    );
    let [saved] = saved_items.as_slice() else {
        panic!("one saved item: {saved_items:?}");
    };
    assert_eq!(saved.item.id.as_str(), id);
    assert_eq!(text_of(&saved.item), "Hello world");
    assert_eq!(text_of(shown_item), "Hello world");
    assert!(
        hits.iter().any(|hit| hit.item_id == id),
        "the finished reply is searchable: {hits:?}"
    );
}

#[tokio::test]
async fn a_replayed_item_is_shown_and_never_saved_again() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    let old = named(ItemFamily::AgentMessage, "old-reply");
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;

    let replayed = publisher
        .publish_commit(
            stamp(&fixture, 2),
            vec![
                HubPublicationFact::ReplayedItem(TypedItemFact::Drafted {
                    correlation: old.clone(),
                    body: reply("from before"),
                }),
                HubPublicationFact::ReplayedItem(TypedItemFact::Completed { correlation: old }),
            ],
            0,
        )
        .await;
    let shown = fixture
        .hub
        .typed_items_snapshot_live(&fixture.session)
        .await
        .expect("typed items");

    assert_eq!(replayed, DurablePublicationOutcome::Shown);
    assert_eq!(shown.items.len(), 1, "the replayed item is shown");
    assert_eq!(saved_numbers(&fixture).await, 0, "nothing was saved");
}

/// R62: the Router's user message is saved by the command owner; neither its echo after the
/// placement nor an echo seen before it is saved by the publisher, and an earlier echo it
/// opened never stops the command owner from finishing the adopted message.
#[tokio::test]
async fn the_routers_user_messages_and_their_echoes_are_never_saved_by_the_publisher() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    publisher
        .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
        .await;
    let router_message = |item_id: &str, text: &str| RouterUserMessage {
        item_id: item_id.parse().expect("item id"),
        turn: "turn-1".parse().expect("turn id"),
        text: BoundedText::whole(text),
        sender: "person".to_owned(),
        display_alias: None,
        body_ref: None,
        first_seen_at_ms: FirstSeenAtMs::try_from(0_u64).expect("time"),
        echo_match_text: text.to_owned(),
    };
    // Placed first, echoed after.
    fixture
        .hub
        .place_router_user_message_live(&fixture.session, router_message("prompt-1", "first"))
        .await
        .expect("placed");
    let late_echo = named(ItemFamily::UserMessage, "echo-1");
    let echoed_after = publisher
        .publish_commit(
            stamp(&fixture, 3),
            vec![drafted(&late_echo, user("first")), completed(&late_echo)],
            0,
        )
        .await;
    // Echoed first, placed after: the echo's item becomes the Router's message.
    let early_echo = named(ItemFamily::UserMessage, "echo-2");
    let echoed_before = publisher
        .publish_commit(
            stamp(&fixture, 4),
            vec![drafted(&early_echo, user("second")), completed(&early_echo)],
            0,
        )
        .await;
    let adopted = fixture
        .hub
        .place_router_user_message_live(&fixture.session, router_message("prompt-2", "second"))
        .await
        .expect("adopted");
    // What the command owner saves for the adopted message (prompt_delivery, R71).
    let adopted_item = Item {
        id: adopted.id.clone(),
        turn: Some("turn-1".parse().expect("turn id")),
        order: adopted.order,
        first_seen_at_ms: adopted.first_seen_at_ms,
        body: ItemBody::User {
            body: UserBody::Message {
                text: BoundedText::whole("second"),
                sender: "person".to_owned(),
                display_alias: None,
                body_ref: None,
            },
        },
    };
    let command_owner_save = fixture
        .writer
        .commit_events(
            log_key(),
            None,
            vec![
                fixture
                    .writer
                    .new_event(SessionLogEventPayload::ItemFinished { item: adopted_item }),
            ],
        )
        .await;
    let ended_turn = publisher
        .publish_commit(stamp(&fixture, 5), vec![finished("turn-1")], 0)
        .await;

    assert_eq!(echoed_after, DurablePublicationOutcome::Shown);
    assert_eq!(echoed_before, DurablePublicationOutcome::Shown);
    assert!(command_owner_save.is_ok(), "{command_owner_save:?}");
    assert_eq!(ended_turn, DurablePublicationOutcome::Shown);
    assert_eq!(
        saved_item_events(&fixture).await,
        [
            (
                "opened",
                adopted.id.as_str().to_owned(),
                adopted.order.get()
            ),
            (
                "finished",
                adopted.id.as_str().to_owned(),
                adopted.order.get()
            ),
        ],
        "only the early echo's opening was saved here; the command owner finished it"
    );
}

/// R47: an item of a batch the log refused or could not save is never shown.
#[tokio::test]
async fn an_item_of_a_batch_the_log_did_not_save_is_never_shown() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    let message = named(ItemFamily::AgentMessage, "msg-1");
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    let mut typed = fixture
        .hub
        .subscribe_typed_items_live(&fixture.session)
        .await
        .expect("subscribe");

    // The log refuses the end of a turn it never saw start, and the item with it.
    let refused = publisher
        .publish_commit(
            stamp(&fixture, 2),
            vec![drafted(&message, reply("unsaved")), ended("never-started")],
            0,
        )
        .await;
    assert_eq!(publisher.saves().status().lost, 1);
    let shown_after_refusal = fixture
        .hub
        .typed_items_snapshot_live(&fixture.session)
        .await
        .expect("typed items");
    // Then the log cannot save at all.
    fixture.writer_stop.cancel();
    while !fixture.writer_task.is_finished() {
        tokio::task::yield_now().await;
    }
    let unsaved = publisher
        .publish_commit(
            stamp(&fixture, 2),
            vec![started("turn-1"), drafted(&message, reply("unsaved too"))],
            0,
        )
        .await;
    let shown_after_failure = fixture
        .hub
        .typed_items_snapshot_live(&fixture.session)
        .await
        .expect("typed items");
    let mut seen: Vec<TypedItemChange> = Vec::new();
    while let Ok(change) = typed.receiver.try_recv() {
        seen.push(change);
    }

    assert_eq!(refused, DurablePublicationOutcome::NotShown);
    assert_eq!(publisher.saves().status().lost, 2);
    assert_eq!(unsaved, DurablePublicationOutcome::NotShown);
    assert_eq!(
        saved_numbers(&fixture).await,
        0,
        "SQLite retained neither batch"
    );
    assert!(
        shown_after_refusal.items.is_empty(),
        "{shown_after_refusal:?}"
    );
    assert!(
        shown_after_failure.items.is_empty(),
        "{shown_after_failure:?}"
    );
    assert!(
        seen.is_empty(),
        "no subscriber saw an unsaved item: {seen:?}"
    );
    assert_eq!(last_applied(&fixture), Some(1));
    assert!(durable_numbers(&fixture).await.is_empty());
}

/// Every event a subscriber has been sent so far, without waiting.
fn emitted(
    receiver: &mut tokio::sync::broadcast::Receiver<collaboration_contracts::HubEvent>,
) -> Vec<SessionEvent> {
    let mut events = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        events.push(event.event);
    }
    events
}

#[tokio::test]
async fn facts_the_log_refuses_by_its_own_rules_reach_no_reader_and_are_never_applied() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    let mut subscriber = fixture
        .hub
        .attach_loaded_live(&fixture.session)
        .await
        .expect("attach")
        .receiver;

    // A turn that never started in the log cannot end in it; the hub alone would take it.
    let outcome = publisher
        .publish_commit(stamp(&fixture, 2), vec![ended("never-started")], 0)
        .await;
    let emitted_after_refusal = emitted(&mut subscriber);
    assert_eq!(outcome, DurablePublicationOutcome::NotShown);
    assert_eq!(publisher.saves().status().lost, 1);

    // The writer still names the rule that refused these facts.
    let refused = fixture
        .writer
        .commit_events(
            log_key(),
            Some(switchboard_session_log::SessionLogSessionInput {
                session_key: log_key(),
                agent_kind: Some("claude".to_owned()),
                agent_session_id: None,
            }),
            vec![fixture.writer.new_event(SessionLogEventPayload::TurnEnded {
                turn_id: super::turn("never-started"),
                outcome: switchboard_session_log::TurnEndOutcome::Lost,
            })],
        )
        .await;
    assert!(matches!(
        refused,
        Err(crate::SessionLogCommitFailure::Refused(
            switchboard_session_log::SessionLogEventRefusal::TurnNotOpen
        ))
    ));
    let stamp_after_refusal = last_applied(&fixture);
    // Control: once the owner rebases (which asks subscribers to attach again), a batch the log
    // accepts reaches a subscriber attached the same way.
    let rebased = publisher
        .publish_rebase(stamp(&fixture, 3), baseline())
        .await;
    let mut subscriber = fixture
        .hub
        .attach_loaded_live(&fixture.session)
        .await
        .expect("attach again")
        .receiver;
    let accepted = publisher
        .publish_commit(stamp(&fixture, 4), vec![started("turn-1")], 0)
        .await;
    let emitted_after_accepted = emitted(&mut subscriber);

    assert_eq!(
        publisher.saves().status().lost,
        1,
        "rebase and later success retain the loss"
    );
    assert!(
        emitted_after_refusal.is_empty(),
        "no lasting fact of the refused batch reached a subscriber: {emitted_after_refusal:?}"
    );
    assert_eq!(
        stamp_after_refusal,
        Some(1),
        "the refused batch's stamp never applied"
    );
    assert_eq!(rebased, DurablePublicationOutcome::Shown);
    assert_eq!(accepted, DurablePublicationOutcome::Shown);
    assert!(
        emitted_after_accepted
            .iter()
            .any(|event| matches!(event, SessionEvent::TurnStarted { turn_id, .. } if turn_id == "turn-1")),
        "the subscriber does receive a batch the log accepts: {emitted_after_accepted:?}"
    );
    assert!(
        !emitted_after_accepted
            .iter()
            .any(|event| matches!(event, SessionEvent::TurnEnded { .. })),
        "the refused end never appears later either: {emitted_after_accepted:?}"
    );
    assert_eq!(
        saved_numbers(&fixture).await,
        1,
        "only the accepted start was saved"
    );
    assert_eq!(durable_numbers(&fixture).await, [1]);
}

fn tool_output(text: &str) -> DraftItemBody {
    DraftItemBody::Assistant(AssistantBody::ToolCall {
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
    })
}

async fn only_saved_item(fixture: &ClosureFixture) -> Item {
    let capture = fixture
        .writer
        .capture_position(&fixture.key)
        .await
        .expect("capture")
        .expect("log");
    let page = fixture
        .writer
        .items_as_of(
            &capture.history_id,
            capture.cut,
            PlaceWindow::Newer {
                after: 0,
                limit: 10,
            },
        )
        .await
        .expect("saved page");
    let [row] = page.as_slice() else {
        panic!("expected one saved item: {page:?}")
    };
    assert_eq!(row.place, row.item.order.get());
    row.item.clone()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NamedUpdate {
    CorrectAfterReplay,
    RepeatAfterReplay,
    FinishAfterReplay,
    CorrectAfterRunningRebase,
}

fn assistant_group(item: &Item) -> &switchboard_session_payloads::GroupPlace {
    let ItemBody::Assistant { group, .. } = &item.body else {
        panic!("expected an assistant item")
    };
    group
}

async fn update_named_item(
    family: ItemFamily,
    body: fn(&str) -> DraftItemBody,
    update: NamedUpdate,
) {
    let fixture = ClosureFixture::new(265).await;
    let correlation = named(family, "stable-name");
    fixture.rebase_and_start("turn-1").await;
    let mut original = vec![drafted(&correlation, body("before"))];
    if update != NamedUpdate::FinishAfterReplay {
        original.push(completed(&correlation));
    }
    fixture.commit_applied(3, original).await;
    let first = only_saved_item(&fixture).await;
    let mut live = fixture
        .writer
        .capture_head_and_subscribe(&fixture.key)
        .await
        .expect("join")
        .expect("log");
    assert_eq!(live.durable_head, 2);
    fixture
        .clock
        .advance(std::time::Duration::from_millis(10))
        .expect("later observation");

    if update == NamedUpdate::CorrectAfterRunningRebase {
        assert_eq!(
            fixture
                .publisher
                .publish_rebase(fixture.stamp(4), running_baseline("turn-1"))
                .await,
            DurablePublicationOutcome::Shown
        );
    } else {
        let mut replay = vec![
            HubPublicationFact::ReplayBoundary,
            HubPublicationFact::ReplayedItem(TypedItemFact::Drafted {
                correlation: correlation.clone(),
                body: body("before"),
            }),
        ];
        if update != NamedUpdate::FinishAfterReplay {
            replay.push(HubPublicationFact::ReplayedItem(TypedItemFact::Completed {
                correlation: correlation.clone(),
            }));
        }
        fixture.commit_applied(4, replay).await;
    }
    assert_eq!(fixture.read_events().await.len(), 2, "reset did not save");
    assert_eq!(only_saved_item(&fixture).await, first);
    let mut facts = vec![drafted(
        &correlation,
        body(if update == NamedUpdate::RepeatAfterReplay {
            "before"
        } else {
            "after"
        }),
    )];
    if update == NamedUpdate::FinishAfterReplay {
        facts.push(completed(&correlation));
    }
    if update != NamedUpdate::RepeatAfterReplay {
        facts.push(finished("turn-1"));
    }
    let outcome = fixture
        .publisher
        .publish_commit(fixture.stamp(5), facts, 0)
        .await;
    assert_eq!(
        outcome,
        DurablePublicationOutcome::Shown,
        "{family:?} {update:?}"
    );

    // The typed view really did allocate a new position for this same named item.
    let shown = fixture
        .hub
        .typed_items_snapshot_live(&fixture.session)
        .await
        .expect("projection");
    let [projected] = shown.items.as_slice() else {
        panic!("expected one shown item")
    };
    assert_eq!(projected.id, first.id);
    assert_ne!(projected.order, first.order);
    assert_ne!(projected.first_seen_at_ms, first.first_seen_at_ms);
    assert_ne!(assistant_group(projected), assistant_group(&first));
    if update != NamedUpdate::CorrectAfterRunningRebase {
        assert_ne!(projected.turn, first.turn);
    }

    let saved = only_saved_item(&fixture).await;
    let later = fixture
        .writer
        .events_after(&live.history_id, live.durable_head, 10)
        .await
        .expect("saved batch");
    let mut published = Vec::new();
    while let Ok(change) = live.changes.try_recv() {
        if let SessionLiveChange::Saved(event) = change {
            published.push(*event);
        }
    }
    assert_eq!(
        published, later,
        "live follow and log agree on every saved event"
    );
    if update == NamedUpdate::RepeatAfterReplay {
        assert!(later.is_empty(), "metadata alone caused a save: {later:?}");
        assert_eq!(saved, first);
        return;
    }

    let [item_event, end] = later.as_slice() else {
        panic!("expected item and turn end: {later:?}")
    };
    assert!(
        matches!(&end.record.payload, SessionLogEventPayload::TurnEnded { turn_id, .. } if turn_id.as_str() == "turn-1")
    );
    let expected = if update == NamedUpdate::FinishAfterReplay {
        SessionLogEventPayload::ItemFinished {
            item: saved.clone(),
        }
    } else {
        SessionLogEventPayload::ItemCorrected {
            item: saved.clone(),
        }
    };
    assert_eq!(item_event.record.payload, expected);
    assert_eq!(saved.id, first.id);
    assert_eq!(saved.order, first.order);
    assert_eq!(saved.turn, first.turn);
    assert_eq!(saved.first_seen_at_ms, first.first_seen_at_ms);
    assert_eq!(assistant_group(&saved), assistant_group(&first));
    let ItemBody::Assistant { body: actual, .. } = &saved.body else {
        panic!("assistant item")
    };
    assert_eq!(DraftItemBody::Assistant(actual.clone()), body("after"));
}

#[tokio::test]
async fn reload_correction_keeps_the_named_message_place_and_batch() {
    update_named_item(
        ItemFamily::AgentMessage,
        reply,
        NamedUpdate::CorrectAfterReplay,
    )
    .await;
}

#[tokio::test]
async fn reload_correction_keeps_the_named_tool_place_and_batch() {
    update_named_item(
        ItemFamily::ToolCall,
        tool_output,
        NamedUpdate::CorrectAfterReplay,
    )
    .await;
}

#[tokio::test]
async fn replaying_unchanged_named_items_does_not_write_a_correction() {
    update_named_item(
        ItemFamily::AgentMessage,
        reply,
        NamedUpdate::RepeatAfterReplay,
    )
    .await;
    update_named_item(
        ItemFamily::ToolCall,
        tool_output,
        NamedUpdate::RepeatAfterReplay,
    )
    .await;
}

#[tokio::test]
async fn open_named_items_finish_at_the_first_place_after_replay() {
    update_named_item(
        ItemFamily::AgentMessage,
        reply,
        NamedUpdate::FinishAfterReplay,
    )
    .await;
    update_named_item(
        ItemFamily::ToolCall,
        tool_output,
        NamedUpdate::FinishAfterReplay,
    )
    .await;
}

#[tokio::test]
async fn completed_named_items_keep_their_place_across_running_projection_replacement() {
    update_named_item(
        ItemFamily::AgentMessage,
        reply,
        NamedUpdate::CorrectAfterRunningRebase,
    )
    .await;
    update_named_item(
        ItemFamily::ToolCall,
        tool_output,
        NamedUpdate::CorrectAfterRunningRebase,
    )
    .await;
}

#[path = "durable_publication_places_test.rs"]
mod places;
