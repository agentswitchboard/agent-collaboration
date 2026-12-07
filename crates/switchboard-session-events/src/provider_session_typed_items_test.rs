use std::{num::NonZeroUsize, sync::Arc};

use collaboration_contracts::SessionEventHub;
use message_board::SessionRef;
use session_event_model::{
    DraftItemBody, ItemCorrelation, ItemFamily, SessionEvent, SessionItem, SessionItemKind,
    SourceItemKey, TypedItemFact,
};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, Item, ItemBody, ItemOrder, PlanEntry, PlanEntryState, SessionBody,
    ToolAction, ToolCall, ToolKind, ToolState,
};
use switchboard_session_store::ProviderOperationStore;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::super::ProviderSessionEventHub;
use super::super::owner_inbox::{
    HubHistoryAvailability, HubPublication, HubPublicationBaseline, HubPublicationFact,
    HubPublicationStamp, HubSessionInbox,
};
use super::{ITEM_LIMIT_BYTES, TypedItemChange, TypedItemView};

fn named(family: ItemFamily, name: &str) -> ItemCorrelation {
    ItemCorrelation {
        family,
        source_key: SourceItemKey::AgentNamed(name.to_owned()),
    }
}

fn local(family: ItemFamily, handle: u64) -> ItemCorrelation {
    ItemCorrelation {
        family,
        source_key: SourceItemKey::LocalHandle(handle),
    }
}

fn tool_body(state: ToolState) -> DraftItemBody {
    DraftItemBody::Assistant(AssistantBody::ToolCall {
        call: Box::new(ToolCall {
            source_name: None,
            kind: ToolKind::Execute,
            title: Some(BoundedText::whole("Run ls")),
            action: ToolAction::Shell {
                command: BoundedText::whole("ls"),
                folder: None,
            },
            state,
            locations: Vec::new(),
            omitted_locations: None,
        }),
    })
}

fn message_body(text: &str) -> DraftItemBody {
    DraftItemBody::Assistant(AssistantBody::Message {
        text: BoundedText::whole(text),
    })
}

fn drafted(correlation: ItemCorrelation, body: DraftItemBody) -> HubPublicationFact {
    HubPublicationFact::Item(TypedItemFact::Drafted { correlation, body })
}

fn flat_started(item_id: &str, kind: SessionItemKind) -> HubPublicationFact {
    HubPublicationFact::Event(SessionEvent::ItemStarted {
        item: SessionItem {
            item_id: item_id.to_owned(),
            kind,
            text: Some(item_id.to_owned()),
        },
    })
}

fn flat_updated(item_id: &str, kind: SessionItemKind) -> HubPublicationFact {
    HubPublicationFact::Event(SessionEvent::ItemUpdated {
        item: SessionItem {
            item_id: item_id.to_owned(),
            kind,
            text: Some(format!("{item_id} done")),
        },
    })
}

fn tool_kind(status: session_event_model::ToolCallStatus) -> SessionItemKind {
    SessionItemKind::ToolCall {
        tool_kind: "execute".to_owned(),
        status,
    }
}

fn group_of(item: &Item) -> &switchboard_session_payloads::GroupPlace {
    match &item.body {
        ItemBody::Assistant { group, .. } => group,
        other => panic!("expected an assistant item, found {other:?}"),
    }
}

struct HubStand {
    _root: tempfile::TempDir,
    hub: Arc<ProviderSessionEventHub>,
    session: SessionRef,
    inbox: HubSessionInbox,
    incarnation: Uuid,
    next_sequence: u64,
    stop: CancellationToken,
}

impl HubStand {
    async fn start() -> Self {
        let root = tempfile::tempdir().expect("temporary store");
        let store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .expect("open real store");
        let hub = Arc::new(ProviderSessionEventHub::new(
            Arc::new(tokio::sync::Mutex::new(store)),
            Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        ));
        let session: SessionRef = serde_json::from_value(serde_json::json!({
            "endpoint": {"serviceId": Uuid::now_v7(), "endpointId": "claude-local"},
            "sessionId": Uuid::now_v7(),
        }))
        .expect("session");
        let (inbox, worker) = hub.owner_inbox(session.clone(), NonZeroUsize::MIN);
        let incarnation = Uuid::now_v7();
        inbox
            .install_incarnation(None, incarnation)
            .expect("install owner");
        let stop = CancellationToken::new();
        tokio::spawn(worker.expect("first worker").run(stop.clone()));
        let mut stand = Self {
            _root: root,
            hub,
            session,
            inbox,
            incarnation,
            next_sequence: 1,
            stop,
        };
        let stamp = stand.stamp();
        stand
            .offer(HubPublication::Rebase {
                stamp,
                baseline: Box::new(HubPublicationBaseline {
                    state: session_event_model::SessionState::Idle,
                    turn_running: false,
                    capabilities: None,
                    settings: None,
                    skills: session_event_model::SkillView::Unknown,
                    history: HubHistoryAvailability::Available,
                }),
            })
            .await;
        stand
    }

    fn stamp(&mut self) -> HubPublicationStamp {
        let stamp = HubPublicationStamp {
            incarnation: self.incarnation,
            sequence: self.next_sequence,
        };
        self.next_sequence += 1;
        stamp
    }

    async fn offer(&self, publication: HubPublication) {
        self.inbox
            .try_offer(publication)
            .expect("enqueued")
            .await
            .expect("worker settled")
            .expect("applied");
    }

    async fn commit(&mut self, facts: Vec<HubPublicationFact>) {
        let stamp = self.stamp();
        self.offer(HubPublication::Commit {
            stamp,
            facts,
            observed_at_seconds: 0,
        })
        .await;
    }
}

impl Drop for HubStand {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// V13: a tool call that finishes late stays where it started, while `attach` stays
/// chronological. A build that orders typed items by their last change lists the tool
/// call after the message and fails here.
#[tokio::test]
async fn a_tool_call_that_finishes_late_keeps_its_first_place() {
    // Arrange
    let mut stand = HubStand::start().await;
    let tool = named(ItemFamily::ToolCall, "call-1");
    let message = named(ItemFamily::AgentMessage, "msg-1");
    let mut changes = stand
        .hub
        .subscribe_typed_items(stand.session.clone())
        .await
        .expect("subscribe")
        .receiver;
    let attach_before = stand
        .hub
        .attach(stand.session.clone())
        .await
        .expect("attach");

    // Act: tool starts, a message appears, then the tool completes.
    stand
        .commit(vec![
            HubPublicationFact::Event(SessionEvent::TurnStarted {
                turn_id: Uuid::now_v7().to_string(),
                input_id: session_event_model::InputId::generate(),
            }),
            flat_started(
                "call-1",
                tool_kind(session_event_model::ToolCallStatus::Pending),
            ),
            drafted(tool.clone(), tool_body(ToolState::Pending)),
            flat_started("msg-1", SessionItemKind::AgentMessage),
            drafted(message.clone(), message_body("listing")),
            flat_updated(
                "call-1",
                tool_kind(session_event_model::ToolCallStatus::Completed),
            ),
            drafted(
                tool.clone(),
                tool_body(ToolState::Completed {
                    output: Some(BoundedText::whole("a\nb")),
                    exit_code: Some(0),
                }),
            ),
        ])
        .await;

    // Assert: the typed view lists the tool call first, no sort applied by the test.
    let snapshot = stand
        .hub
        .typed_items_snapshot(stand.session.clone())
        .await
        .expect("snapshot");
    assert_eq!(snapshot.items.len(), 2);
    let (first, second) = (&snapshot.items[0], &snapshot.items[1]);
    assert!(matches!(
        &first.body,
        ItemBody::Assistant { body: AssistantBody::ToolCall { call }, .. }
            if matches!(call.state, ToolState::Completed { exit_code: Some(0), .. })
    ));
    assert!(matches!(
        &second.body,
        ItemBody::Assistant {
            body: AssistantBody::Message { .. },
            ..
        }
    ));
    assert!(first.order < second.order);
    assert!(first.turn.is_some(), "a live item carries its turn");
    // A message after a tool call is drawn in a new group, each with its own place.
    let (tool_group, message_group) = (group_of(first), group_of(second));
    assert_ne!(tool_group.id, message_group.id);
    assert!(tool_group.order < first.order);
    assert!(first.order < message_group.order && message_group.order < second.order);

    // Assert: the update replaced only the body; the id and place are the placed ones.
    let placed = changes.recv().await.expect("placed tool");
    let TypedItemChange::Placed(placed_tool) = placed else {
        panic!("expected the tool to be placed first, got {placed:?}");
    };
    assert!(matches!(
        changes.recv().await,
        Ok(TypedItemChange::Placed(_))
    ));
    let Ok(TypedItemChange::Updated(updated_tool)) = changes.recv().await else {
        panic!("expected the tool update");
    };
    assert_eq!(
        (
            &updated_tool.id,
            updated_tool.order,
            updated_tool.first_seen_at_ms
        ),
        (
            &placed_tool.id,
            placed_tool.order,
            placed_tool.first_seen_at_ms
        )
    );
    assert_eq!(group_of(&updated_tool), group_of(&placed_tool));

    // Assert: attach is still chronological by sequence (D11): the tool's latest flat
    // event now follows the message, exactly as before this view existed.
    let attach_after = stand
        .hub
        .attach(stand.session.clone())
        .await
        .expect("attach");
    let sequences = attach_after
        .snapshot
        .iter()
        .map(|event| event.sequence)
        .collect::<Vec<_>>();
    let mut sorted = sequences.clone();
    sorted.sort_unstable();
    assert_eq!(sequences, sorted);
    let item_order = attach_after
        .snapshot
        .iter()
        .filter_map(|event| match &event.event {
            SessionEvent::ItemStarted { item } | SessionEvent::ItemUpdated { item } => {
                Some(item.item_id.as_str())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(item_order, ["msg-1", "call-1"]);
    assert!(attach_after.latest_issued_sequence > attach_before.latest_issued_sequence);
}

/// V13: a turn with a tool call and no assistant text still has its group and place.
#[tokio::test]
async fn a_tool_only_turn_has_its_group() {
    // Arrange
    let mut stand = HubStand::start().await;

    // Act
    stand
        .commit(vec![
            HubPublicationFact::Event(SessionEvent::TurnStarted {
                turn_id: Uuid::now_v7().to_string(),
                input_id: session_event_model::InputId::generate(),
            }),
            drafted(
                named(ItemFamily::ToolCall, "only"),
                tool_body(ToolState::Pending),
            ),
        ])
        .await;

    // Assert
    let snapshot = stand
        .hub
        .typed_items_snapshot(stand.session.clone())
        .await
        .expect("snapshot");
    let [only] = snapshot.items.as_slice() else {
        panic!("expected one item, got {:?}", snapshot.items);
    };
    assert!(group_of(only).order < only.order);
}

/// R25: a message and a tool call with the same agent string are two items, and only
/// agent-named ids survive a reload; handle ids are made again.
#[test]
fn families_keep_same_strings_apart_and_reload_keeps_only_named_ids() {
    // Arrange
    let mut view = TypedItemView::new(4);
    let tool = named(ItemFamily::ToolCall, "same");
    let message = named(ItemFamily::AgentMessage, "same");
    let unnamed = local(ItemFamily::Plan, 0);
    let plan_body = DraftItemBody::Assistant(AssistantBody::Plan {
        entries: vec![PlanEntry {
            text: "step".to_owned(),
            state: PlanEntryState::Pending,
            priority: None,
        }],
    });

    // Act
    for (correlation, body) in [
        (tool.clone(), tool_body(ToolState::Pending)),
        (message, message_body("hi")),
        (unnamed.clone(), plan_body.clone()),
    ] {
        view.apply(TypedItemFact::Drafted { correlation, body }, 1)
            .expect("drafted");
    }
    let before = view.snapshot(1).items;
    view.reset(2, true);
    for (correlation, body) in [
        (tool.clone(), tool_body(ToolState::Pending)),
        (unnamed, plan_body),
    ] {
        view.apply(TypedItemFact::Drafted { correlation, body }, 2)
            .expect("replayed");
    }
    let after = view.snapshot(2).items;

    // Assert
    assert_eq!(before.len(), 3);
    assert_ne!(
        before[0].id, before[1].id,
        "families keep equal strings apart"
    );
    assert_eq!(
        after[0].id, before[0].id,
        "the agent-named tool keeps its id"
    );
    assert_ne!(
        after[1].id, before[2].id,
        "the handle-named plan gets a new id"
    );
    assert_eq!(view.correlation_of(&after[0].id), Some(tool));
}

/// D47 last guard: an item still over the limit after its part caps becomes a notice at
/// the same id and place, carrying its kind and encoded size; never dropped.
#[test]
fn an_item_still_over_the_limit_becomes_a_notice_at_its_place() {
    // Arrange: plan entries have no part cap of their own.
    let mut view = TypedItemView::new(4);
    let huge = DraftItemBody::Assistant(AssistantBody::Plan {
        entries: (0..64)
            .map(|index| PlanEntry {
                text: format!("{index}{}", "x".repeat(8 * 1024)),
                state: PlanEntryState::Pending,
                priority: None,
            })
            .collect(),
    });
    let correlation = local(ItemFamily::Plan, 7);

    // Act
    view.apply(
        TypedItemFact::Drafted {
            correlation: correlation.clone(),
            body: message_body("small"),
        },
        5,
    )
    .expect("small first");
    let placed = view.snapshot(0).items[0].clone();
    view.apply(
        TypedItemFact::Drafted {
            correlation,
            body: huge,
        },
        6,
    )
    .expect("huge update");

    // Assert
    let [guarded] = view.snapshot(0).items.try_into().expect("still one item");
    assert_eq!((&guarded.id, guarded.order), (&placed.id, placed.order));
    let ItemBody::Session {
        body:
            SessionBody::OversizedNotice {
                original_kind,
                full_bytes,
            },
    } = &guarded.body
    else {
        panic!("expected the oversized notice, got {:?}", guarded.body);
    };
    assert_eq!(original_kind, "plan");
    assert!(full_bytes.get() > u64::try_from(ITEM_LIMIT_BYTES).expect("limit"));
    assert!(serde_json::to_vec(&guarded).expect("encode").len() <= ITEM_LIMIT_BYTES);
}

/// One drawn change: which item, which family, and whether it is a draft or a completion.
struct DrawnStep {
    correlation: ItemCorrelation,
    complete: bool,
}

fn drawn_step(case: &hegel::TestCase) -> DrawnStep {
    use hegel::generators as gs;
    let key = case.draw(gs::integers::<u8>().max_value(5));
    let family = match case.draw(gs::integers::<u8>().max_value(2)) {
        0 => ItemFamily::ToolCall,
        1 => ItemFamily::AgentMessage,
        _ => ItemFamily::UserMessage,
    };
    DrawnStep {
        correlation: named(family, &key.to_string()),
        complete: case.draw(gs::booleans()),
    }
}

/// A body for `family` whose text names the step, so a later draft is told apart.
fn step_body(family: ItemFamily, step: usize) -> (DraftItemBody, String) {
    let text = format!("body {step}");
    let body = match family {
        ItemFamily::ToolCall => DraftItemBody::Assistant(AssistantBody::ToolCall {
            call: Box::new(ToolCall {
                source_name: None,
                kind: ToolKind::Execute,
                title: Some(BoundedText::whole(text.clone())),
                action: ToolAction::NotReported,
                state: ToolState::Pending,
                locations: Vec::new(),
                omitted_locations: None,
            }),
        }),
        ItemFamily::UserMessage => {
            DraftItemBody::User(switchboard_session_payloads::UserBody::Message {
                text: BoundedText::whole(text.clone()),
                sender: String::new(),
            })
        }
        _ => message_body(&text),
    };
    (body, text)
}

fn body_text(item: &Item) -> Option<&str> {
    match &item.body {
        ItemBody::Assistant {
            body: AssistantBody::ToolCall { call },
            ..
        } => call.title.as_ref().map(BoundedText::text),
        ItemBody::Assistant {
            body: AssistantBody::Message { text },
            ..
        }
        | ItemBody::User {
            body: switchboard_session_payloads::UserBody::Message { text, .. },
        } => Some(text.text()),
        _ => None,
    }
}

/// R24 against a model: after every drawn draft or completion the view holds exactly the
/// drafted items (none dropped, none drained), in first-draft order, each at its first id
/// and place with its latest body; the change stream says placed, updated and completed
/// exactly when the model does. Every case ends by placing, updating and completing one
/// item, and the reach of each transition is counted.
#[hegel::test]
fn any_draft_order_keeps_every_item_at_its_first_place(case: hegel::TestCase) {
    use hegel::generators as gs;
    let mut view = TypedItemView::new(4096);
    let mut changes = view.attach(0).receiver;
    // The model: first-draft order, each item's first id and place, latest text, completion.
    let mut drafted: Vec<ItemCorrelation> = Vec::new();
    let mut placed: std::collections::HashMap<
        ItemCorrelation,
        (switchboard_session_payloads::ItemId, ItemOrder),
    > = std::collections::HashMap::new();
    let mut latest: std::collections::HashMap<ItemCorrelation, String> =
        std::collections::HashMap::new();
    let mut completed = std::collections::HashSet::new();
    let (mut placements, mut updates, mut completions) = (0usize, 0usize, 0usize);
    let mut steps = (0..case.draw(gs::integers::<u8>().max_value(40)))
        .map(|_| drawn_step(&case))
        .collect::<Vec<_>>();
    let last = named(ItemFamily::ToolCall, "every-case");
    steps.extend([false, false, true].map(|complete| DrawnStep {
        correlation: last.clone(),
        complete,
    }));
    for (
        step,
        DrawnStep {
            correlation,
            complete,
        },
    ) in steps.into_iter().enumerate()
    {
        // Act
        let fact = if complete {
            TypedItemFact::Completed {
                correlation: correlation.clone(),
            }
        } else {
            let (body, text) = step_body(correlation.family, step);
            latest.insert(correlation.clone(), text);
            TypedItemFact::Drafted {
                correlation: correlation.clone(),
                body,
            }
        };
        view.apply(fact, 0).expect("applied");

        // Assert: the change the model expects, and only it.
        let change = changes.try_recv().ok();
        if complete {
            if placed.contains_key(&correlation) && completed.insert(correlation.clone()) {
                completions += 1;
                assert_eq!(
                    change,
                    Some(TypedItemChange::Completed(placed[&correlation].0.clone()))
                );
            } else {
                assert_eq!(
                    change, None,
                    "no change for a repeated or unknown completion"
                );
            }
        } else if let Some((id, order)) = placed.get(&correlation) {
            updates += 1;
            assert!(matches!(&change,
                Some(TypedItemChange::Updated(item)) if item.id == *id && item.order == *order));
        } else {
            placements += 1;
            let Some(TypedItemChange::Placed(item)) = change else {
                panic!("a first draft is placed, got {change:?}");
            };
            drafted.push(correlation.clone());
            placed.insert(correlation.clone(), (item.id, item.order));
        }

        // Assert: the whole view against the model.
        let snapshot = view.snapshot(0).items;
        assert_eq!(
            snapshot.len(),
            drafted.len(),
            "every drafted item is present"
        );
        for (item, correlation) in snapshot.iter().zip(&drafted) {
            let (id, order) = &placed[correlation];
            assert_eq!(
                (&item.id, item.order),
                (id, *order),
                "first id and place kept"
            );
            assert_eq!(view.correlation_of(&item.id).as_ref(), Some(correlation));
            assert_eq!(
                body_text(item),
                Some(latest[correlation].as_str()),
                "latest body"
            );
            if let ItemBody::Assistant { group, .. } = &item.body {
                assert!(group.order < item.order);
            }
        }
        assert!(
            snapshot
                .windows(2)
                .all(|pair| pair[0].order < pair[1].order)
        );
    }
    assert!(
        placements >= 1 && updates >= 1 && completions >= 1,
        "every transition reached"
    );
}
