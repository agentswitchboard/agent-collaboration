//! The item adapter's plan for each batch, against the log's own rules: what it saves, in
//! which order, and which live text it tells.

use session_event_model::{ItemCorrelation, ItemFamily, SourceItemKey};
use switchboard_session_log::{SessionLogEventPayload, TurnEndOutcome};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemId, ItemOrder,
    SessionBody, ToolAction, ToolCall, ToolKind, ToolState, TurnId, UserBody,
};

use super::{
    ItemLogPlan, ItemLogStep, LiveTextStep, SessionLogItemRecord, StagedItemChange,
    StagedItemOwner, TypedItemChange,
};
use crate::{LivePartKind, LiveTextAddition};

fn turn() -> TurnId {
    "turn-1".parse().expect("turn id")
}

fn id(name: &str) -> ItemId {
    name.parse().expect("item id")
}

fn named(family: ItemFamily, name: &str) -> ItemCorrelation {
    ItemCorrelation {
        family,
        source_key: SourceItemKey::AgentNamed(name.to_owned()),
    }
}

fn item(name: &str, order: u64, body: ItemBody) -> Item {
    Item {
        id: id(name),
        turn: Some(turn()),
        order: ItemOrder::from(order),
        first_seen_at_ms: FirstSeenAtMs::try_from(0_u64).expect("time"),
        body,
    }
}

fn assistant(body: AssistantBody) -> ItemBody {
    ItemBody::Assistant {
        group: GroupPlace {
            id: "group".parse().expect("group id"),
            order: ItemOrder::from(0),
        },
        body,
    }
}

fn message(name: &str, text: &str) -> Item {
    item(
        name,
        1,
        assistant(AssistantBody::Message {
            text: BoundedText::whole(text),
        }),
    )
}

fn tool(name: &str, state: ToolState) -> Item {
    item(
        name,
        2,
        assistant(AssistantBody::ToolCall {
            call: Box::new(ToolCall {
                source_name: None,
                kind: ToolKind::Execute,
                title: None,
                action: ToolAction::NotReported,
                state,
                locations: Vec::new(),
                omitted_locations: None,
            }),
        }),
    )
}

fn user_message(name: &str, text: &str) -> Item {
    item(
        name,
        3,
        ItemBody::User {
            body: UserBody::Message {
                text: BoundedText::whole(text),
                sender: String::new(),
                display_alias: None,
                body_ref: None,
            },
        },
    )
}

fn agent(change: TypedItemChange, correlation: ItemCorrelation) -> ItemLogStep {
    ItemLogStep::Change(StagedItemChange {
        revision: 0,
        change,
        owner: StagedItemOwner::Agent(correlation),
    })
}

fn started() -> ItemLogStep {
    ItemLogStep::Lasting(SessionLogEventPayload::TurnStarted { turn_id: turn() })
}

fn ended(outcome: TurnEndOutcome) -> ItemLogStep {
    ItemLogStep::Lasting(SessionLogEventPayload::TurnEnded {
        turn_id: turn(),
        outcome,
    })
}

fn plan(record: &mut SessionLogItemRecord, steps: Vec<ItemLogStep>) -> ItemLogPlan {
    record.plan_batch(steps)
}

fn payloads(plan: &ItemLogPlan) -> Vec<SessionLogEventPayload> {
    plan.events
        .iter()
        .map(|(payload, _)| payload.clone())
        .collect()
}

fn append(name: &str, part: &str, part_revision: u32, from_byte: u32, text: &str) -> LiveTextStep {
    LiveTextStep::Append(LiveTextAddition {
        item_id: id(name),
        part_id: part.parse().expect("part id"),
        part_revision,
        from_byte,
        text: text.to_owned(),
    })
}

fn begin(name: &str, part: &str, kind: LivePartKind, part_revision: u32) -> LiveTextStep {
    LiveTextStep::Begin {
        item_id: id(name),
        part_id: part.parse().expect("part id"),
        kind,
        part_revision,
    }
}

#[test]
fn a_streamed_message_opens_empty_tells_its_text_live_and_finishes_whole_before_its_turn_ends() {
    let mut record = SessionLogItemRecord::default();
    let reply = named(ItemFamily::AgentMessage, "msg-1");

    let opened = plan(
        &mut record,
        vec![
            started(),
            agent(
                TypedItemChange::Placed(message("reply", "Hel")),
                reply.clone(),
            ),
        ],
    );
    let streamed = plan(
        &mut record,
        vec![agent(
            TypedItemChange::Updated(message("reply", "Hello world")),
            reply.clone(),
        )],
    );
    let finished = plan(
        &mut record,
        vec![
            agent(TypedItemChange::Completed(id("reply")), reply),
            ended(TurnEndOutcome::Ended),
        ],
    );

    assert_eq!(
        payloads(&opened),
        [
            SessionLogEventPayload::TurnStarted { turn_id: turn() },
            SessionLogEventPayload::ItemOpened {
                item: message("reply", "")
            },
        ],
        "the opening saves no streamed text"
    );
    assert_eq!(
        opened
            .events
            .get(1)
            .and_then(|(_, context)| context.agent_message_id.as_deref()),
        Some("msg-1")
    );
    assert_eq!(
        opened.live,
        [
            (2, begin("reply", "text", LivePartKind::Text, 1)),
            (2, append("reply", "text", 1, 0, "Hel")),
        ]
    );
    assert!(streamed.events.is_empty(), "streaming saves no event");
    assert_eq!(
        streamed.live,
        [(0, append("reply", "text", 1, 3, "lo world"))]
    );
    assert_eq!(
        payloads(&finished),
        [
            SessionLogEventPayload::ItemFinished {
                item: message("reply", "Hello world")
            },
            SessionLogEventPayload::TurnEnded {
                turn_id: turn(),
                outcome: TurnEndOutcome::Ended
            },
        ]
    );
}

#[test]
fn text_that_no_longer_continues_what_was_told_starts_a_new_revision_from_its_first_byte() {
    let mut record = SessionLogItemRecord::default();
    let reply = named(ItemFamily::AgentMessage, "msg-1");
    plan(
        &mut record,
        vec![agent(
            TypedItemChange::Placed(message("reply", "Hello")),
            reply.clone(),
        )],
    );

    let replaced = plan(
        &mut record,
        vec![agent(
            TypedItemChange::Updated(message("reply", "…llo, world")),
            reply,
        )],
    );

    assert!(replaced.events.is_empty());
    assert_eq!(
        replaced.live,
        [
            (0, begin("reply", "text", LivePartKind::Text, 2)),
            (0, append("reply", "text", 2, 0, "…llo, world")),
        ]
    );
}

#[test]
fn a_running_tools_output_streams_as_tool_output_and_its_finish_carries_the_agents_call_id() {
    let mut record = SessionLogItemRecord::default();
    let call = named(ItemFamily::ToolCall, "call-7");
    let running = |output: &str| ToolState::Running {
        output_so_far: Some(BoundedText::whole(output)),
    };

    let opened = plan(
        &mut record,
        vec![agent(
            TypedItemChange::Placed(tool("run", running("a"))),
            call.clone(),
        )],
    );
    let more = plan(
        &mut record,
        vec![agent(
            TypedItemChange::Updated(tool("run", running("ab"))),
            call.clone(),
        )],
    );
    let done = ToolState::Completed {
        output: Some(BoundedText::whole("ab")),
        exit_code: Some(0),
    };
    let finished = plan(
        &mut record,
        vec![
            agent(
                TypedItemChange::Updated(tool("run", done.clone())),
                call.clone(),
            ),
            agent(TypedItemChange::Completed(id("run")), call),
        ],
    );

    assert_eq!(
        payloads(&opened),
        [SessionLogEventPayload::ItemOpened {
            item: tool(
                "run",
                ToolState::Running {
                    output_so_far: None
                }
            )
        }]
    );
    assert_eq!(
        opened.live,
        [
            (1, begin("run", "toolOutput", LivePartKind::ToolOutput, 1)),
            (1, append("run", "toolOutput", 1, 0, "a")),
        ]
    );
    assert_eq!(more.live, [(0, append("run", "toolOutput", 1, 1, "b"))]);
    assert_eq!(
        payloads(&finished),
        [SessionLogEventPayload::ItemFinished {
            item: tool("run", done)
        }]
    );
    assert_eq!(
        finished
            .events
            .first()
            .and_then(|(_, context)| context.agent_tool_call_id.as_deref()),
        Some("call-7")
    );
}

#[test]
fn an_item_placed_and_finished_in_one_batch_is_saved_once_finished() {
    let mut record = SessionLogItemRecord::default();
    let note = named(ItemFamily::SessionNote, "note");
    let body = item(
        "note",
        4,
        ItemBody::Session {
            body: SessionBody::Notice {
                text: "compacted".to_owned(),
            },
        },
    );

    let one_shot = plan(
        &mut record,
        vec![
            agent(TypedItemChange::Placed(body.clone()), note.clone()),
            agent(TypedItemChange::Completed(id("note")), note),
        ],
    );

    assert_eq!(
        payloads(&one_shot),
        [SessionLogEventPayload::ItemFinished { item: body }]
    );
    assert!(one_shot.live.is_empty());
}

#[test]
fn the_routers_own_message_is_never_saved_here() {
    let mut record = SessionLogItemRecord::default();
    let router = |change| {
        ItemLogStep::Change(StagedItemChange {
            revision: 0,
            change,
            owner: StagedItemOwner::Router,
        })
    };

    let placed = plan(
        &mut record,
        vec![
            router(TypedItemChange::Placed(user_message("prompt", "hi"))),
            router(TypedItemChange::Completed(id("prompt"))),
            ended(TurnEndOutcome::Ended),
        ],
    );

    assert_eq!(
        payloads(&placed),
        [SessionLogEventPayload::TurnEnded {
            turn_id: turn(),
            outcome: TurnEndOutcome::Ended
        }]
    );
    assert!(placed.live.is_empty());
}

#[test]
fn an_agent_user_message_stays_open_until_its_turn_ends_and_the_router_may_adopt_it() {
    let mut record = SessionLogItemRecord::default();
    let echo = named(ItemFamily::UserMessage, "user-1");
    let kept = named(ItemFamily::UserMessage, "user-2");
    let opened = plan(
        &mut record,
        vec![
            agent(
                TypedItemChange::Placed(user_message("echo", "hi")),
                echo.clone(),
            ),
            agent(TypedItemChange::Completed(id("echo")), echo),
            agent(
                TypedItemChange::Placed(user_message("kept", "yo")),
                kept.clone(),
            ),
            agent(TypedItemChange::Completed(id("kept")), kept),
        ],
    );

    // The Router adopted the echo as its own message before the turn ended.
    record.mark_adopted_by_router(&id("echo"));
    let ended_turn = record.plan_batch(vec![ended(TurnEndOutcome::Ended)]);

    assert_eq!(
        payloads(&opened),
        [
            SessionLogEventPayload::ItemOpened {
                item: user_message("echo", "")
            },
            SessionLogEventPayload::ItemOpened {
                item: user_message("kept", "")
            },
        ],
        "a user message on a turn is never finished before its turn ends"
    );
    assert_eq!(
        payloads(&ended_turn),
        [
            SessionLogEventPayload::ItemFinished {
                item: user_message("kept", "yo")
            },
            SessionLogEventPayload::TurnEnded {
                turn_id: turn(),
                outcome: TurnEndOutcome::Ended
            },
        ],
        "the adopted echo is the command owner's to finish"
    );
}

#[test]
fn a_finished_item_that_changes_again_is_corrected() {
    let mut record = SessionLogItemRecord::default();
    let reply = named(ItemFamily::AgentMessage, "msg-1");
    plan(
        &mut record,
        vec![
            agent(
                TypedItemChange::Placed(message("reply", "one")),
                reply.clone(),
            ),
            agent(TypedItemChange::Completed(id("reply")), reply.clone()),
        ],
    );

    let corrected = plan(
        &mut record,
        vec![agent(
            TypedItemChange::Updated(message("reply", "two")),
            reply.clone(),
        )],
    );
    let unchanged = plan(
        &mut record,
        vec![agent(
            TypedItemChange::Updated(message("reply", "two")),
            reply,
        )],
    );

    assert_eq!(
        payloads(&corrected),
        [SessionLogEventPayload::ItemCorrected {
            item: message("reply", "two")
        }]
    );
    assert!(
        unchanged.events.is_empty(),
        "the same body is not saved twice"
    );
}

#[test]
fn a_lost_turn_interrupts_its_unfinished_items_before_it_ends() {
    let mut record = SessionLogItemRecord::default();
    let reply = named(ItemFamily::AgentMessage, "msg-1");
    plan(
        &mut record,
        vec![agent(
            TypedItemChange::Placed(message("reply", "half")),
            reply,
        )],
    );

    let lost = plan(&mut record, vec![ended(TurnEndOutcome::Lost)]);

    assert_eq!(
        payloads(&lost),
        [
            SessionLogEventPayload::ItemInterrupted {
                item: message("reply", "half")
            },
            SessionLogEventPayload::TurnEnded {
                turn_id: turn(),
                outcome: TurnEndOutcome::Lost
            },
        ]
    );
}

#[test]
fn a_batch_whose_save_did_not_land_is_taken_back_so_no_later_close_names_its_item() {
    let mut record = SessionLogItemRecord::default();
    let reply = named(ItemFamily::AgentMessage, "msg-1");
    let unsaved = plan(
        &mut record,
        vec![agent(
            TypedItemChange::Placed(message("reply", "lost")),
            reply,
        )],
    );

    record.revert(unsaved.undo);
    let ended_turn = plan(&mut record, vec![ended(TurnEndOutcome::Lost)]);

    assert_eq!(
        payloads(&ended_turn),
        [SessionLogEventPayload::TurnEnded {
            turn_id: turn(),
            outcome: TurnEndOutcome::Lost
        }],
        "an item the log never opened is never interrupted"
    );
}

#[test]
fn a_reply_placed_and_finished_in_one_batch_is_saved_once_finished_with_no_live_text() {
    let mut record = SessionLogItemRecord::default();
    let reply = named(ItemFamily::AgentMessage, "msg-1");

    let one_shot = plan(
        &mut record,
        vec![
            agent(
                TypedItemChange::Placed(message("reply", "He")),
                reply.clone(),
            ),
            agent(
                TypedItemChange::Updated(message("reply", "Hello")),
                reply.clone(),
            ),
            agent(TypedItemChange::Completed(id("reply")), reply),
        ],
    );

    assert_eq!(
        payloads(&one_shot),
        [SessionLogEventPayload::ItemFinished {
            item: message("reply", "Hello")
        }]
    );
    assert!(one_shot.live.is_empty(), "{:?}", one_shot.live);
}

fn described(command: &str, state: ToolState) -> Item {
    let mut item = tool("run", state);
    let ItemBody::Assistant {
        body: AssistantBody::ToolCall { call },
        ..
    } = &mut item.body
    else {
        panic!("tool")
    };
    call.action = ToolAction::Shell {
        command: BoundedText::whole(command),
        folder: None,
    };
    item
}

#[test]
fn first_input_then_wait_then_run_save_only_changes_and_stop_after_four_openings() {
    let mut record = SessionLogItemRecord::default();
    let update = |item| {
        vec![agent(
            TypedItemChange::Updated(item),
            named(ItemFamily::ToolCall, "agent-id"),
        )]
    };
    let initial = plan(&mut record, update(tool("run", ToolState::Pending)));
    assert_eq!(initial.events.len(), 1);
    let first = described("p", ToolState::Pending);
    let saved = plan(&mut record, update(first.clone()));
    assert_eq!(
        payloads(&saved),
        [SessionLogEventPayload::ItemOpened {
            item: first.clone()
        }]
    );
    record.revert(saved.undo);
    assert_eq!(plan(&mut record, update(first)).events.len(), 1);
    let waiting = described("pw", ToolState::Pending);
    assert!(plan(&mut record, update(waiting.clone())).events.is_empty());
    let wait = SessionLogEventPayload::ApprovalWaitOpened {
        private_ref: "wait".to_owned(),
        turn_id: Some(turn()),
        item_id: Some(id("agent-id")),
    };
    let (_, _, undo) = record.approval_description(&wait).unwrap();
    record.undo_approval(undo);
    assert_eq!(
        record.approval_description(&wait).unwrap().0,
        SessionLogEventPayload::ItemOpened { item: waiting }
    );
    let running = described(
        "pwd",
        ToolState::Running {
            output_so_far: None,
        },
    );
    assert_eq!(
        payloads(&plan(&mut record, update(running.clone()))),
        [SessionLogEventPayload::ItemOpened { item: running }]
    );
    for state in [
        ToolState::Pending,
        ToolState::Running {
            output_so_far: None,
        },
    ] {
        assert!(
            plan(&mut record, update(described("pwd -P", state)))
                .events
                .is_empty()
        );
        assert!(record.approval_description(&wait).is_none());
    }
}

#[test]
fn simultaneous_input_and_output_save_before_streaming_and_late_input_keeps_the_cursor() {
    let update = |item| {
        vec![agent(
            TypedItemChange::Updated(item),
            named(ItemFamily::ToolCall, "agent-id"),
        )]
    };
    let output = |text: &str| ToolState::Running {
        output_so_far: Some(BoundedText::whole(text)),
    };
    for together in [true, false] {
        let mut record = SessionLogItemRecord::default();
        plan(&mut record, update(tool("run", ToolState::Pending)));
        let first = if together {
            described("pwd", output("abc"))
        } else {
            tool("run", output("abc"))
        };
        let batch = plan(&mut record, update(first));
        let at = usize::from(together);
        assert_eq!(batch.events.len(), at);
        if together {
            assert_eq!(
                payloads(&batch),
                [SessionLogEventPayload::ItemOpened {
                    item: described(
                        "pwd",
                        ToolState::Running {
                            output_so_far: None
                        }
                    )
                }]
            );
        }
        assert_eq!(
            batch.live,
            [
                (at, begin("run", "toolOutput", LivePartKind::ToolOutput, 1)),
                (at, append("run", "toolOutput", 1, 0, "abc"))
            ]
        );
        let late = plan(&mut record, update(described("pwd -P", output("abc"))));
        assert!(late.events.is_empty() && late.live.is_empty());
        let more = plan(&mut record, update(described("pwd -P", output("abcdef"))));
        assert!(more.events.is_empty());
        assert_eq!(more.live, [(0, append("run", "toolOutput", 1, 3, "def"))]);
        let end = plan(
            &mut record,
            update(described(
                "pwd -P",
                ToolState::Completed {
                    output: Some(BoundedText::whole("abcdef")),
                    exit_code: Some(0),
                },
            )),
        );
        assert!(end.events.is_empty());
        let batch = plan(
            &mut record,
            vec![agent(
                TypedItemChange::Completed(id("run")),
                named(ItemFamily::ToolCall, "agent-id"),
            )],
        );
        assert_eq!(
            payloads(&batch),
            [SessionLogEventPayload::ItemFinished {
                item: described(
                    "pwd -P",
                    ToolState::Completed {
                        output: Some(BoundedText::whole("abcdef")),
                        exit_code: Some(0)
                    }
                )
            }]
        );
    }
}

#[tokio::test]
async fn a_refused_tool_refresh_saves_the_original_wait_once_and_an_uncertain_save_is_not_repeated()
{
    use crate::{
        ApprovalWaitRecord, RecordingBudget, SessionLogCommitFailure, SessionLogWriter,
        provider_session_event_hub::SessionHistory,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use switchboard_session_log::{
        SessionLogFaultPoint, SessionLogKey, SessionLogSessionInput, SessionLogStore,
    };
    use tokio_util::sync::CancellationToken;

    for lose_answer in [false, true] {
        let folder = tempfile::tempdir().expect("log");
        let groups = Arc::new(AtomicUsize::new(0));
        let count = groups.clone();
        let lose = Arc::new(AtomicBool::new(false));
        let store = SessionLogStore::open(&folder.path().join(crate::SESSION_LOG_FILE_NAME))
            .await
            .expect("open")
            .with_lost_answer_for_test(lose.clone())
            .with_probe(Box::new(move |point| {
                if point == SessionLogFaultPoint::GroupBegun {
                    count.fetch_add(1, Ordering::SeqCst);
                }
            }));
        let (writer, task) = SessionLogWriter::with_store(
            store,
            Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
            RecordingBudget::default(),
        );
        writer.run_startup_recovery().await.expect("repair");
        let stop = CancellationToken::new();
        let task = tokio::spawn(task.run(stop.clone()));
        let key = SessionLogKey::new("approval");
        let session = SessionLogSessionInput {
            session_key: key.clone(),
            agent_kind: None,
            agent_session_id: None,
        };
        let history = Arc::new(tokio::sync::Mutex::new(SessionHistory::new(8)));
        writer.register_tool_waits(&key, history.clone());
        let update = |command| {
            agent(
                TypedItemChange::Updated(described(command, ToolState::Pending)),
                named(ItemFamily::ToolCall, "agent-id"),
            )
        };
        {
            let mut history = history.lock().await;
            let record = &mut history.typed.log_record;
            assert_eq!(plan(record, vec![update("p")]).events.len(), 1);
            assert!(plan(record, vec![update("pwd")]).events.is_empty());
        }
        // A stale adapter still considers the tool open. The file already
        // finished it, so a second opening must be refused by the real log.
        let item = described("p", ToolState::Pending);
        let prior = if lose_answer {
            SessionLogEventPayload::ItemOpened { item }
        } else {
            SessionLogEventPayload::ItemFinished { item }
        };
        writer
            .commit_events(
                key.clone(),
                Some(session.clone()),
                vec![writer.new_event(prior)],
            )
            .await
            .expect("seed");
        let wait = ApprovalWaitRecord {
            private_ref: "wait-1".into(),
            turn_id: Some(turn()),
            item_id: Some(id("agent-id")),
        };
        let before = groups.load(Ordering::SeqCst);
        lose.store(lose_answer, Ordering::SeqCst);
        let answer = writer
            .force_wait_open(session.clone(), wait.clone(), "run".into())
            .await;
        let attempts = groups.load(Ordering::SeqCst) - before;
        let durable = writer
            .durable_cut(&key, 1)
            .await
            .expect("cut")
            .expect("session");
        assert!(!lose.load(Ordering::SeqCst));
        let saved = durable.events.last().expect("durable wait");
        assert_eq!(
            saved.record.payload,
            SessionLogEventPayload::ApprovalWaitOpened {
                private_ref: wait.private_ref.clone(),
                turn_id: wait.turn_id.clone(),
                item_id: wait.item_id.clone(),
            }
        );
        if lose_answer {
            assert!(matches!(answer, Err(SessionLogCommitFailure::NotSaved(_))));
            assert_eq!(attempts, 1);
            assert_eq!(durable.events.len(), 2);
            assert_eq!(
                durable.events[0].record.payload,
                SessionLogEventPayload::ItemOpened {
                    item: described("pwd", ToolState::Pending),
                }
            );
        } else {
            assert_eq!(answer.expect("wait-only save"), saved.event_id);
            assert_eq!(attempts, 2);
            assert_eq!(durable.events.len(), 1);
            assert!(
                history
                    .lock()
                    .await
                    .typed
                    .log_record
                    .approval_description(&saved.record.payload)
                    .is_some(),
                "refusal must roll back the description checkpoint"
            );
            let before = groups.load(Ordering::SeqCst);
            let duplicate = writer
                .force_wait_open(
                    session,
                    ApprovalWaitRecord {
                        item_id: None,
                        ..wait
                    },
                    "run".into(),
                )
                .await;
            assert!(matches!(
                duplicate,
                Err(SessionLogCommitFailure::Refused(
                    crate::SessionLogEventRefusal::WaitAlreadyOpened
                ))
            ));
            assert_eq!(
                groups.load(Ordering::SeqCst) - before,
                1,
                "no retry for a lone wait"
            );
        }
        stop.cancel();
        task.await.expect("writer task");
    }
}

#[test]
fn reverting_an_old_batch_cannot_restore_a_tool_in_a_replaced_history() {
    let mut record = SessionLogItemRecord::default();
    let update = |command| {
        agent(
            TypedItemChange::Updated(described(command, ToolState::Pending)),
            named(ItemFamily::ToolCall, "agent-id"),
        )
    };
    plan(&mut record, vec![update("first")]);
    let old_batch = plan(&mut record, vec![update("old")]);
    record.replace_history();
    let current = described("current", ToolState::Pending);
    let new_batch = plan(&mut record, vec![update("current")]);
    assert_eq!(
        payloads(&new_batch),
        [SessionLogEventPayload::ItemOpened {
            item: current.clone()
        }]
    );
    record.revert(old_batch.undo);
    assert_eq!(record.saved_item(&id("run")), Some(&current));
}
