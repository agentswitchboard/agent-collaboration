//! Typed items through the composed path: ACP `session/update` bodies run through the real
//! ACP projection and the reader's own fact conversions, then the Host's lifecycle
//! admission, the production session owner and publisher, into the real stamped hub.
//! Only the SDK transport is left out (no agent process starts).

use super::acp_replay::AcpTurns;
use super::*;
use provider_session_machines::{
    SessionGeneration,
    harness_lifecycle::{EventRefusal, SessionLifecycleFact, SessionObservation, StreamTurn},
};
use script::ScriptControls;
use serde_json::{Value, json};
use session_event_model::{
    DraftItemBody, ItemCorrelation, ItemFamily, SourceItemKey, TypedItemFact,
};
use switchboard_session_events::TypedItemsSnapshot;
use switchboard_session_payloads::{
    AssistantBody, BoundedText, DecimalCount, FileChange, FileChangeKind, FileDiff, Item, ItemBody,
    PlanEntry, PlanEntryPriority, PlanEntryState, SessionBody, ToolAction, ToolState,
};

const ITEM_LIMIT_BYTES: usize = 384 * 1024;

fn message(id: &str, text: &str) -> Value {
    json!({"sessionUpdate": "agent_message_chunk", "messageId": id,
           "content": {"type": "text", "text": text}})
}

fn thought(text: &str) -> Value {
    json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": text}})
}

fn shell_call(id: &str, command: &str, status: &str) -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": "Run", "kind": "execute",
           "status": status, "rawInput": {"command": command}})
}

fn tool_update(id: &str, status: &str, text: &str) -> Value {
    json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": status,
           "content": [{"type": "content", "content": {"type": "text", "text": text}}]})
}

async fn start(turns: AcpTurns) -> (ScriptedRestore, Arc<ScriptedHarness>) {
    ScriptedRestore::start_with_controls(
        ReplayCapture::Complete,
        ScriptControls {
            history: Some(Arc::new(turns)),
            ..Default::default()
        },
    )
    .await
}

/// Load, then wait until the activation's live stream has been reported.
async fn load_live(test: &mut ScriptedRestore) -> SessionGeneration {
    let (_, settlement) = test.restore().await;
    assert!(matches!(settlement.reply,
        SessionOwnerReply::RestoreFinished(result)
            if matches!(result.disposition, RestoreDisposition::Restored { .. })));
    while test.journal.recv().await != Some(ScriptObservation::LiveReported) {}
    let SessionLifecycle::Live { generation } = test.handle.snapshots().borrow().lifecycle else {
        panic!("the loaded owner is live");
    };
    generation
}

async fn close_live(test: &ScriptedRestore, generation: SessionGeneration) {
    let close = record_operation(
        &test.fixture,
        &test.target,
        ProviderOperationKind::ConversationClose,
    )
    .await;
    let receipt = test.calls.expect_settlement(close);
    test.handle
        .try_submit(
            test.address,
            SessionOwnerCommand::Close {
                generation,
                attempt: CloseAttempt(close),
            },
        )
        .expect("submit close")
        .await
        .expect("close acknowledgement")
        .expect("close admission");
    assert!(matches!(
        receipt.await.expect("close settlement").reply,
        SessionOwnerReply::CloseFinished {
            outcome: CloseOutcome::Confirmed,
            ..
        }
    ));
}

/// The hub's typed items once everything reported so far is decided and applied: a command
/// round trip (the owner takes completions before commands, so every reported fact has been
/// admitted or dropped), then the owner's publication current (every batch applied). No
/// polling: a wrong build fails the assertions that follow instead of waiting.
async fn settled(test: &ScriptedRestore, generation: SessionGeneration) -> TypedItemsSnapshot {
    let _accepted_or_refused = test
        .handle
        .try_submit(
            test.address,
            SessionOwnerCommand::AcceptSettings { generation },
        )
        .expect("submit the settling command")
        .await
        .expect("the owner answered the settling command");
    test.handle
        .snapshots()
        .wait_for(|snapshot| snapshot.publication == PublicationStatus::Current)
        .await
        .expect("publication current");
    test.hub
        .typed_items_snapshot_live(&test.board)
        .await
        .expect("typed snapshot")
}

fn tool_call(item: &Item) -> Option<&switchboard_session_payloads::ToolCall> {
    match &item.body {
        ItemBody::Assistant {
            body: AssistantBody::ToolCall { call },
            ..
        } => Some(call),
        _ => None,
    }
}

fn message_text(item: &Item) -> Option<&BoundedText> {
    match &item.body {
        ItemBody::Assistant {
            body: AssistantBody::Message { text } | AssistantBody::Thinking { text },
            ..
        } => Some(text),
        _ => None,
    }
}

fn uuid_v7(item: &Item) -> Uuid {
    let id = Uuid::parse_str(item.id.as_str()).expect("the Router's item id is a UUID");
    assert_eq!(id.get_version_num(), 7, "item ids are UUIDv7");
    id
}

/// Live and replay together reach the stamped hub; a fact for another run is refused and
/// publishes nothing; the hub's flat items are byte-for-byte what the projection sent.
#[tokio::test]
async fn live_and_replay_typed_items_reach_the_stamped_hub_and_flat_events_are_unchanged() {
    // Arrange
    let (mut test, script) = start(AcpTurns {
        replay: vec![
            message("m-1", "saved answer"),
            thought("saved thinking"),
            shell_call("t-1", "ls", "pending"),
            tool_update("t-1", "completed", "a\nb"),
        ],
        live: vec![
            message("m-2", "live answer"),
            json!({"sessionUpdate": "tool_call", "toolCallId": "e-1", "title": "Edit",
                   "kind": "edit", "status": "completed",
                   "content": [{"type": "diff", "path": "/repo/a.rs", "oldText": "a", "newText": "b"}]}),
        ],
    })
    .await;

    // Act
    let generation = load_live(&mut test).await;
    let snapshot = settled(&test, generation).await;

    // Assert: the history's items first, in projection order, then the live ones.
    let items = &snapshot.items;
    assert_eq!(items.len(), 5, "{items:?}");
    assert_eq!(
        message_text(&items[0]).map(BoundedText::text),
        Some("saved answer")
    );
    assert!(matches!(&items[1].body,
        ItemBody::Assistant { body: AssistantBody::Thinking { text }, .. } if text.text() == "saved thinking"));
    let replayed_tool = tool_call(&items[2]).expect("replayed tool call");
    assert_eq!(
        replayed_tool.action,
        ToolAction::Shell {
            command: BoundedText::whole("ls"),
            folder: None
        }
    );
    assert_eq!(
        replayed_tool.state,
        ToolState::Completed {
            output: Some(BoundedText::whole("a\nb")),
            exit_code: None
        }
    );
    assert_eq!(
        message_text(&items[3]).map(BoundedText::text),
        Some("live answer")
    );
    assert!(matches!(&tool_call(&items[4]).expect("live edit").action,
        ToolAction::FileChange { changes, omitted_changes: None }
            if changes[0].path == BoundedText::whole("/repo/a.rs")));
    for item in items {
        uuid_v7(item);
    }

    // Assert: a fact naming another run is refused before the owner and publishes nothing.
    let port = script
        .run_events(test.address.incarnation)
        .expect("the live run's event port");
    let other_run = SessionGeneration::from_number(generation.number() + 100);
    let refused = port
        .send(SessionLifecycleFact::StreamFlush {
            run: other_run,
            turn: StreamTurn::Observed(None),
            observations: vec![SessionObservation::Item(TypedItemFact::Drafted {
                correlation: ItemCorrelation {
                    family: ItemFamily::AgentMessage,
                    source_key: SourceItemKey::AgentNamed("retired".to_owned()),
                },
                body: DraftItemBody::Assistant(AssistantBody::Message {
                    text: BoundedText::whole("must not publish"),
                }),
            })],
        })
        .await;
    assert_eq!(refused, Err(EventRefusal::Retired));

    // Assert: every flat item the hub keeps is byte-for-byte the projection's last event
    // for that item, and its completion.
    let sent = script.sent_flat(test.address.incarnation);
    let retained = test
        .hub
        .attach_loaded_live(&test.board)
        .await
        .expect("flat history")
        .snapshot;
    let mut checked = 0;
    for event in &sent {
        let id = match event {
            SessionEvent::ItemStarted { item } | SessionEvent::ItemUpdated { item } => {
                item.item_id.clone()
            }
            SessionEvent::ItemCompleted { item_id } => item_id.clone(),
            _ => continue,
        };
        let last_sent = |completion: bool| {
            sent.iter().rev().find(|candidate| match candidate {
                SessionEvent::ItemCompleted { item_id } => completion && *item_id == id,
                SessionEvent::ItemStarted { item } | SessionEvent::ItemUpdated { item } => {
                    !completion && item.item_id == id
                }
                _ => false,
            })
        };
        let kept = |completion: bool| {
            retained
                .iter()
                .map(|hub| &hub.event)
                .find(|candidate| match candidate {
                    SessionEvent::ItemCompleted { item_id } => completion && *item_id == id,
                    SessionEvent::ItemStarted { item } | SessionEvent::ItemUpdated { item } => {
                        !completion && item.item_id == id
                    }
                    _ => false,
                })
        };
        for completion in [false, true] {
            let expected =
                last_sent(completion).map(|event| serde_json::to_vec(event).expect("encode"));
            let actual = kept(completion).map(|event| serde_json::to_vec(event).expect("encode"));
            assert_eq!(
                actual, expected,
                "flat item {id} (completion: {completion})"
            );
        }
        checked += 1;
    }
    assert!(checked >= 5, "every projected flat item was compared");
    assert_eq!(
        settled(&test, generation).await,
        snapshot,
        "the refused fact published nothing"
    );
    test.shutdown().await;
}

fn user_message(text: &str) -> Value {
    json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": text}})
}

/// R21 through the production load replay: a history of two turns, recovered by the
/// replay, keeps each item in the turn the flat history started for it, and the flat
/// history keeps each turn's items between its start and end.
#[tokio::test]
async fn items_loaded_from_two_recovered_turns_keep_their_turns() {
    // Arrange
    let (mut test, _script) = start(AcpTurns {
        replay: vec![
            user_message("first question"),
            message("a-1", "first answer"),
            shell_call("t-1", "ls", "completed"),
            user_message("second question"),
            message("a-2", "second answer"),
        ],
        live: Vec::new(),
    })
    .await;

    // Act
    let generation = load_live(&mut test).await;
    let snapshot = settled(&test, generation).await;
    let flat = test
        .hub
        .attach_loaded_live(&test.board)
        .await
        .expect("flat history")
        .snapshot
        .into_iter()
        .map(|hub| hub.event)
        .collect::<Vec<_>>();

    // Assert: the flat history recovered two turns, in order.
    let turns_started = flat
        .iter()
        .filter_map(|event| match event {
            SessionEvent::TurnStarted { turn_id, .. } => Some(turn_id.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [first_turn, second_turn] = turns_started.as_slice() else {
        panic!("two recovered turns: {flat:?}");
    };
    let position = |wanted: &dyn Fn(&SessionEvent) -> bool| {
        flat.iter()
            .position(wanted)
            .expect("the flat event is kept")
    };
    let started = |turn: &str| {
        position(
            &|event| matches!(event, SessionEvent::TurnStarted { turn_id, .. } if turn_id == turn),
        )
    };
    let ended = |turn: &str| {
        position(
            &|event| matches!(event, SessionEvent::TurnEnded { turn_id, .. } if turn_id == turn),
        )
    };
    let item_started = |text: &str| {
        position(&|event| {
            matches!(event, SessionEvent::ItemStarted { item }
            if item.text.as_deref() == Some(text))
        })
    };
    assert!(started(first_turn) < item_started("first question"));
    assert!(item_started("first answer") < ended(first_turn));
    assert!(ended(first_turn) < started(second_turn));
    assert!(started(second_turn) < item_started("second question"));
    assert!(item_started("second answer") < ended(second_turn));

    // Assert: every stamped item carries the turn the flat history started for it.
    let turns = snapshot
        .items
        .iter()
        .map(|item| item.turn.as_ref().map(|turn| turn.as_str().to_owned()))
        .collect::<Vec<_>>();
    let first = Some(first_turn.clone());
    let second = Some(second_turn.clone());
    assert_eq!(
        turns,
        vec![first.clone(), first.clone(), first, second.clone(), second],
        "{:?}",
        snapshot.items
    );
    test.shutdown().await;
}

/// V15 end to end: a real close and a second load keep agent-named UUIDv7 ids, give the
/// unnamed thinking a new id under a higher history number, and a later update to the tool
/// sharing the message's id string changes only the tool. The closed run's event port is
/// refused and publishes nothing.
#[tokio::test]
async fn a_close_and_reload_keep_named_ids_and_raise_the_history_number() {
    // Arrange
    let (mut test, script) = start(AcpTurns {
        replay: vec![
            message("same", "I'll run it"),
            thought("thinking it over"),
            shell_call("same", "ls", "pending"),
        ],
        live: vec![tool_update("same", "completed", "done")],
    })
    .await;
    let completed = |snapshot: &TypedItemsSnapshot| {
        snapshot.items.len() == 3
            && tool_call(&snapshot.items[2]).is_some_and(|call| {
                call.state
                    == ToolState::Completed {
                        output: Some(BoundedText::whole("done")),
                        exit_code: None,
                    }
            })
    };
    let first_run = load_live(&mut test).await;
    let before = settled(&test, first_run).await;
    assert!(completed(&before), "{before:?}");
    let stale_port = script
        .run_events(test.address.incarnation)
        .expect("the first run's event port");

    // Act: close, then load the same history again.
    close_live(&test, first_run).await;
    let second_run = load_live(&mut test).await;
    let after = settled(&test, second_run).await;

    // Assert
    assert!(completed(&after), "{after:?}");
    assert!(after.replay_epoch > before.replay_epoch);
    let (message_before, thinking_before, tool_before) =
        (&before.items[0], &before.items[1], &before.items[2]);
    let (message_after, thinking_after, tool_after) =
        (&after.items[0], &after.items[1], &after.items[2]);
    assert_eq!(uuid_v7(message_after), uuid_v7(message_before));
    assert_eq!(uuid_v7(tool_after), uuid_v7(tool_before));
    assert_ne!(uuid_v7(thinking_after), uuid_v7(thinking_before));
    assert_ne!(
        message_after.id, tool_after.id,
        "families keep the same string apart"
    );
    assert_eq!(
        message_text(message_after).map(BoundedText::text),
        Some("I'll run it"),
        "the update for the tool named `same` did not touch the message named `same`"
    );
    assert_eq!(
        test.hub
            .typed_item_correlation_live(&test.board, &tool_after.id)
            .await
            .expect("kept agent id"),
        Some(ItemCorrelation {
            family: ItemFamily::ToolCall,
            source_key: SourceItemKey::AgentNamed("same".to_owned()),
        })
    );

    // Assert: the closed run's port was retired at close, so the Host refuses its fact
    // before the owner (the owner's own late-run check is its unit test's job).
    let stale = stale_port
        .send(SessionLifecycleFact::StreamFlush {
            run: first_run,
            turn: StreamTurn::Observed(None),
            observations: vec![SessionObservation::Item(TypedItemFact::Drafted {
                correlation: ItemCorrelation {
                    family: ItemFamily::AgentMessage,
                    source_key: SourceItemKey::AgentNamed("stale".to_owned()),
                },
                body: DraftItemBody::Assistant(AssistantBody::Message {
                    text: BoundedText::whole("from the closed run"),
                }),
            })],
        })
        .await;
    assert_eq!(stale, Err(EventRefusal::Retired));
    let current_port = script
        .run_events(test.address.incarnation)
        .expect("the second run's event port");
    current_port
        .send(SessionLifecycleFact::StreamFlush {
            run: second_run,
            turn: StreamTurn::Observed(None),
            observations: vec![SessionObservation::Item(TypedItemFact::Drafted {
                correlation: ItemCorrelation {
                    family: ItemFamily::AgentMessage,
                    source_key: SourceItemKey::AgentNamed("current".to_owned()),
                },
                body: DraftItemBody::Assistant(AssistantBody::Message {
                    text: BoundedText::whole("from the live run"),
                }),
            })],
        })
        .await
        .expect("the live run admits its fact");
    // The live fact is decided before the settling command, and it alone publishes.
    let final_view = settled(&test, second_run).await;
    assert_eq!(final_view.items.len(), 4, "{final_view:?}");
    assert_eq!(
        message_text(&final_view.items[3]).map(BoundedText::text),
        Some("from the live run")
    );
    test.shutdown().await;
}

/// V19 composed: built-to-size ACP updates projected, admitted and stamped by the hub;
/// every stamped item encodes within 384 KiB, the five-file edit is exact file by file,
/// and the over-limit plan is a notice carrying the exact size of the item it replaced.
#[tokio::test]
async fn every_stamped_item_from_oversized_acp_updates_fits_one_frame() {
    // Arrange
    let reply_chunk = format!("{}\n", "r\"é".repeat(25 * 1024));
    let thought_chunk = format!("{}\n", "t\\é".repeat(25 * 1024));
    let running_output = format!("BEGIN{}END", "out \"x\"\n".repeat(5 * 1024));
    let files = five_file_edit();
    let diffs = files
        .iter()
        .map(|file| match &file.old {
            Some(old) => json!({"type": "diff", "path": file.path, "oldText": old,
                                "newText": file.new}),
            None => json!({"type": "diff", "path": file.path, "newText": file.new}),
        })
        .collect::<Vec<_>>();
    let plan_texts = (0..65)
        .map(|index| format!("{index}{}", "p".repeat(8 * 1024)))
        .collect::<Vec<_>>();
    let plan_entries = plan_texts
        .iter()
        .map(|text| json!({"content": text, "priority": "medium", "status": "pending"}))
        .collect::<Vec<_>>();
    let mut live = vec![message("big", &format!("START{reply_chunk}"))];
    live.extend((0..3).map(|_| message("big", &reply_chunk)));
    live.push(message("big", "END"));
    live.extend((0..4).map(|_| thought(&thought_chunk)));
    live.push(
        json!({"sessionUpdate": "tool_call", "toolCallId": "run", "title": "Run",
                     "kind": "execute", "status": "in_progress", "rawInput": {"command": "yes"},
                     "content": [{"type": "content",
                                  "content": {"type": "text", "text": running_output}}]}),
    );
    live.push(
        json!({"sessionUpdate": "tool_call", "toolCallId": "edit", "title": "Edit five",
                     "kind": "edit", "status": "completed", "content": diffs}),
    );
    live.push(json!({"sessionUpdate": "plan", "entries": plan_entries}));
    let (mut test, _script) = start(AcpTurns {
        replay: Vec::new(),
        live,
    })
    .await;

    // Act
    let generation = load_live(&mut test).await;
    let snapshot = settled(&test, generation).await;

    // Assert: every stamped item fits one frame.
    for item in &snapshot.items {
        let bytes = serde_json::to_vec(item).expect("encode stamped item").len();
        assert!(bytes <= ITEM_LIMIT_BYTES, "stamped item is {bytes} bytes");
    }
    let [reply, thinking, running, edit, plan] = snapshot.items.as_slice() else {
        panic!("five items");
    };
    let reply = message_text(reply).expect("the reply stays a message, cut, not a notice");
    assert!(reply.is_cut() && reply.text().starts_with("START") && reply.text().ends_with("END"));
    assert!(matches!(&thinking.body,
        ItemBody::Assistant { body: AssistantBody::Thinking { text }, .. } if text.is_cut()));
    let ToolState::Running {
        output_so_far: Some(latest),
    } = &tool_call(running).expect("running tool").state
    else {
        panic!("the running tool keeps its latest output");
    };
    assert!(latest.is_cut() && latest.text().ends_with("END"));
    assert!(serde_json::to_string(latest.text()).expect("encode").len() - 2 <= 16 * 1024);
    // Assert: every file listed in the agent's order with its path and change kind; the
    // first three diffs whole, the fourth (the first over the 192 KiB diff budget) and the
    // small fifth after it kept only as their full size.
    let ToolAction::FileChange {
        changes,
        omitted_changes: None,
    } = &tool_call(edit).expect("edit").action
    else {
        panic!("the five-file edit, every file listed");
    };
    let expected_changes = files
        .iter()
        .enumerate()
        .map(|(index, file)| FileChange {
            path: BoundedText::whole(file.path),
            change: if file.old.is_some() {
                FileChangeKind::Changed
            } else {
                FileChangeKind::Added
            },
            diff: Some(if index < 3 {
                FileDiff::Texts {
                    old: file.old.clone(),
                    new: file.new.clone(),
                }
            } else {
                FileDiff::Cut {
                    bytes: DecimalCount::from(file.full_bytes()),
                }
            }),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        changes.iter().map(change_summary).collect::<Vec<_>>(),
        expected_changes
            .iter()
            .map(change_summary)
            .collect::<Vec<_>>(),
        "path, change kind and kept text or full size, file by file in the agent's order"
    );
    assert!(
        *changes == expected_changes,
        "the kept diff texts are the agent's own"
    );

    // Assert: the plan is a notice whose full size is the exact encoding of the item it
    // replaced: its id, turn, place and first-seen time, in the edit's group (a plan after
    // a tool call joins the open group).
    let ItemBody::Assistant { group, .. } = &edit.body else {
        panic!("the edit is an assistant item");
    };
    let replaced = Item {
        body: ItemBody::Assistant {
            group: group.clone(),
            body: AssistantBody::Plan {
                entries: plan_texts
                    .into_iter()
                    .map(|text| PlanEntry {
                        text,
                        state: PlanEntryState::Pending,
                        priority: Some(PlanEntryPriority::Medium),
                    })
                    .collect(),
            },
        },
        ..plan.clone()
    };
    let replaced_bytes = serde_json::to_vec(&replaced).expect("encode").len() as u64;
    assert!(
        replaced_bytes > ITEM_LIMIT_BYTES as u64,
        "the plan case is over the limit"
    );
    assert!(
        matches!(&plan.body,
        ItemBody::Session { body: SessionBody::OversizedNotice { original_kind, full_bytes } }
            if original_kind == "plan" && full_bytes.get() == replaced_bytes),
        "{:?} should carry {replaced_bytes} bytes",
        plan.body
    );
    test.shutdown().await;
}

/// A file change without its diff text: path, change kind, and the kept text's sizes or
/// the cut diff's full size, so a failure names the file without printing its diff.
fn change_summary(change: &FileChange) -> String {
    let diff = match &change.diff {
        Some(FileDiff::Texts { old, new }) => format!(
            "whole(old {:?} bytes, new {} bytes)",
            old.as_ref().map(String::len),
            new.len()
        ),
        Some(FileDiff::UnifiedPatch { patch }) => format!("patch({} bytes)", patch.len()),
        Some(FileDiff::Cut { bytes }) => format!("cut({} bytes)", bytes.get()),
        None => "no diff".to_owned(),
    };
    format!("{} {:?} {diff}", change.path.text(), change.change)
}

/// One file of the five-file edit, as the agent reports it.
struct EditedFile {
    path: &'static str,
    old: Option<String>,
    new: String,
}

impl EditedFile {
    /// The size a cut diff keeps: the old and new text, unencoded.
    fn full_bytes(&self) -> u64 {
        (self.old.as_ref().map_or(0, String::len) + self.new.len()) as u64
    }

    /// The diff's size against the item's diff budget, measured on its encoding.
    fn encoded_bytes(&self) -> usize {
        let encoded = |text: &str| serde_json::to_string(text).expect("encode").len() - 2;
        self.old.as_deref().map_or(0, encoded) + encoded(&self.new)
    }
}

/// Five files, changed and added, whose encoded diffs fit the 192 KiB budget through the
/// third and overflow at the fourth; the fifth is small and must still be cut, because
/// every diff after the first that does not fit is cut.
fn five_file_edit() -> Vec<EditedFile> {
    let lines = |count: usize| "+x\n".repeat(count);
    let files = vec![
        EditedFile {
            path: "/repo/src/a.rs",
            old: Some("fn a() {}\n".to_owned()),
            new: lines(10 * 1024),
        },
        EditedFile {
            path: "/repo/src/new_b.rs",
            old: None,
            new: lines(15 * 1024),
        },
        EditedFile {
            path: "/repo/src/c.rs",
            old: Some("fn c() {}\n".to_owned()),
            new: lines(20 * 1024),
        },
        EditedFile {
            path: "/repo/src/d.rs",
            old: Some("fn d() {}\n".to_owned()),
            new: lines(5 * 1024),
        },
        EditedFile {
            path: "/repo/src/new_e.rs",
            old: None,
            new: "e\n".to_owned(),
        },
    ];
    let within_budget = |count: usize| {
        files
            .iter()
            .take(count)
            .map(EditedFile::encoded_bytes)
            .sum::<usize>()
            <= 192 * 1024
    };
    assert!(
        within_budget(3) && !within_budget(4),
        "the case is sized to overflow at the fourth file"
    );
    files
}
