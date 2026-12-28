//! The ACP projection fills each tool call's item with what the agent reported (R22,
//! R23, R28), next to the flat events it already published, which stay as they were.

use std::sync::{Arc, Mutex};

use agent_client_protocol::schema::v1::{SessionUpdate, ToolCall as AcpToolCall};
use serde_json::{Value, json};
use session_event_model::{
    DraftItemBody, ItemFamily, SessionEvent, SessionItem, SessionItemKind, SkillView,
    SourceItemKey, ToolCallStatus, TypedItemFact,
};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FileChangeKind, FileDiff, RawInput, ToolAction, ToolCall, ToolKind,
    ToolState,
};

use super::{AcpToolCallRecord, ToolInputReport};
use crate::provider_item_projection::ProviderItemProjection;
use crate::{EventSinkClosed, HistoryReplayFuture, SessionEventSink};

#[path = "provider_item_projection_v19_test.rs"]
mod v19;

#[derive(Default)]
pub(crate) struct RecordingSink {
    pub(crate) flat: Mutex<Vec<SessionEvent>>,
    pub(crate) typed: Mutex<Vec<TypedItemFact>>,
}

impl SessionEventSink for RecordingSink {
    fn publish_skill_view(&self, _: &str, _: SkillView) -> Result<(), EventSinkClosed> {
        Ok(())
    }

    fn begin_history_replay(&self, _: &str) -> HistoryReplayFuture<'_> {
        Box::pin(async { Ok(()) })
    }

    fn publish(&self, _: &str, event: SessionEvent) -> Result<(), EventSinkClosed> {
        self.flat.lock().map_err(|_| EventSinkClosed)?.push(event);
        Ok(())
    }

    fn publish_typed_item(&self, _: &str, fact: TypedItemFact) -> Result<(), EventSinkClosed> {
        self.typed.lock().map_err(|_| EventSinkClosed)?.push(fact);
        Ok(())
    }
}

pub(crate) fn projection() -> (ProviderItemProjection, Arc<RecordingSink>) {
    let sink = Arc::new(RecordingSink::default());
    (
        ProviderItemProjection::new(
            "session".to_owned(),
            Arc::clone(&sink) as Arc<dyn SessionEventSink>,
            Arc::new(crate::test_behavior::TestProviderBehavior),
        ),
        sink,
    )
}

pub(crate) fn observe(projection: &mut ProviderItemProjection, update: Value) {
    let update: SessionUpdate = serde_json::from_value(update).expect("ACP update");
    projection.observe(&update, None).expect("observed");
}

/// The latest typed body drafted for the agent's tool call `id`.
pub(crate) fn latest_tool(sink: &RecordingSink, id: &str) -> ToolCall {
    sink.typed
        .lock()
        .expect("typed")
        .iter()
        .rev()
        .find_map(|fact| match fact {
            TypedItemFact::Drafted {
                correlation,
                body: DraftItemBody::Assistant(AssistantBody::ToolCall { call }),
            } if correlation.family == ItemFamily::ToolCall
                && correlation.source_key == SourceItemKey::AgentNamed(id.to_owned()) =>
            {
                Some((**call).clone())
            }
            _ => None,
        })
        .expect("a drafted tool call")
}

fn text_output(state: &ToolState) -> Option<&BoundedText> {
    match state {
        ToolState::Running { output_so_far } => output_so_far.as_ref(),
        ToolState::Completed { output, .. } | ToolState::Failed { output, .. } => output.as_ref(),
        ToolState::Pending | ToolState::Declined { .. } => None,
    }
}

/// Claude through ACP runs a shell command: the command, output and exit code reach the
/// item (R28 case 1). The flat events the hub already gets are exactly as before.
#[test]
fn a_shell_command_carries_its_command_output_and_exit_code() {
    // Arrange
    let (mut projection, sink) = projection();

    // Act
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call", "toolCallId": "toolu_1", "title": "`ls -la`",
               "kind": "execute", "status": "pending",
               "rawInput": {"command": "ls -la", "description": "List files"}}),
    );
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "toolu_1",
               "status": "completed",
               "content": [{"type": "content", "content": {"type": "text", "text": "a\nb"}}],
               "rawOutput": {"exit_code": 0}}),
    );

    // Assert: the typed item.
    let call = latest_tool(&sink, "toolu_1");
    assert_eq!(call.kind, ToolKind::Execute);
    assert_eq!(call.title, Some(BoundedText::whole("`ls -la`")));
    assert_eq!(
        call.action,
        ToolAction::Shell {
            command: BoundedText::whole("ls -la"),
            folder: None
        }
    );
    assert_eq!(
        call.state,
        ToolState::Completed {
            output: Some(BoundedText::whole("a\nb")),
            exit_code: Some(0)
        }
    );
    // Assert: the flat events are unchanged by the typed drafts flowing beside them.
    let tool_item = |status| SessionItem {
        item_id: "toolu_1".to_owned(),
        kind: SessionItemKind::ToolCall {
            tool_kind: "execute".to_owned(),
            status,
        },
        text: Some("`ls -la`".to_owned()),
    };
    assert_eq!(
        *sink.flat.lock().expect("flat"),
        vec![
            SessionEvent::ItemStarted {
                item: tool_item(ToolCallStatus::Pending)
            },
            SessionEvent::ItemUpdated {
                item: tool_item(ToolCallStatus::Completed)
            },
        ]
    );
}

/// A partial update replaces only what it carries; earlier input, title and files stay.
#[test]
fn a_partial_update_keeps_the_fields_it_does_not_carry() {
    // Arrange
    let (mut projection, sink) = projection();
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call", "toolCallId": "t", "title": "Read config",
               "kind": "read", "status": "pending",
               "rawInput": {"file_path": "/repo/config.toml"},
               "locations": [{"path": "/repo/config.toml", "line": 4}]}),
    );

    // Act
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "t", "status": "in_progress"}),
    );

    // Assert
    let call = latest_tool(&sink, "t");
    assert_eq!(call.title, Some(BoundedText::whole("Read config")));
    assert_eq!(
        call.action,
        ToolAction::Other {
            input: RawInput::Value {
                value: json!({"file_path": "/repo/config.toml"})
            }
        }
    );
    assert_eq!(call.locations.len(), 1);
    assert_eq!(call.locations[0].path.text(), "/repo/config.toml");
    assert_eq!(call.locations[0].line, Some(4));
    assert_eq!(
        call.state,
        ToolState::Running {
            output_so_far: None
        }
    );
}

/// "Completed" with an error text stays completed, with that text as its output; no exit
/// code is read out of prose (R23).
#[test]
fn completed_with_error_text_is_not_guessed_to_have_failed() {
    // Arrange
    let (mut projection, sink) = projection();
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call", "toolCallId": "t", "title": "Run",
               "kind": "execute", "status": "pending", "rawInput": {"command": "false"}}),
    );

    // Act
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "t", "status": "completed",
               "content": [{"type": "content",
                            "content": {"type": "text", "text": "Error: exit code 1"}}]}),
    );

    // Assert
    assert_eq!(
        latest_tool(&sink, "t").state,
        ToolState::Completed {
            output: Some(BoundedText::whole("Error: exit code 1")),
            exit_code: None
        }
    );
}

/// No input and no output reported stay "not reported", never an empty value (R22, R23).
#[test]
fn nothing_reported_is_not_turned_into_empty() {
    // Arrange
    let (mut projection, sink) = projection();

    // Act
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call", "toolCallId": "t", "title": "Think",
               "kind": "think", "status": "completed"}),
    );

    // Assert
    let call = latest_tool(&sink, "t");
    assert_eq!(call.action, ToolAction::NotReported);
    assert_eq!(
        call.state,
        ToolState::Completed {
            output: None,
            exit_code: None
        }
    );
    assert_eq!(text_output(&call.state), None);
}

/// Cursor through ACP edits a file: the path and the change reach the item (R28 case 2).
#[test]
fn a_file_edit_carries_its_path_and_change() {
    // Arrange
    let (mut projection, sink) = projection();

    // Act
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call", "toolCallId": "edit-1", "title": "Edit main.rs",
               "kind": "edit", "status": "completed",
               "content": [{"type": "diff", "path": "/repo/src/main.rs",
                            "oldText": "fn main() {}\n", "newText": "fn main() { run() }\n"},
                           {"type": "diff", "path": "/repo/src/new.rs", "newText": "mod x;\n"}],
               "locations": [{"path": "/repo/src/main.rs"}]}),
    );

    // Assert
    let call = latest_tool(&sink, "edit-1");
    let ToolAction::FileChange {
        changes,
        omitted_changes,
    } = &call.action
    else {
        panic!("expected a file change, got {:?}", call.action);
    };
    assert_eq!(changes.len(), 2);
    assert_eq!(*omitted_changes, None);
    assert_eq!(changes[0].path, BoundedText::whole("/repo/src/main.rs"));
    assert_eq!(changes[0].change, FileChangeKind::Changed);
    assert_eq!(
        changes[0].diff,
        Some(FileDiff::Texts {
            old: Some("fn main() {}\n".to_owned()),
            new: "fn main() { run() }\n".to_owned()
        })
    );
    assert_eq!(changes[1].change, FileChangeKind::Added);
    assert_eq!(call.locations[0].path.text(), "/repo/src/main.rs");
}

/// A message and a tool call the agent gives the same id are two families (R25).
#[test]
fn equal_agent_strings_stay_in_their_own_families() {
    // Arrange
    let (mut projection, sink) = projection();

    // Act
    observe(
        &mut projection,
        json!({"sessionUpdate": "agent_message_chunk", "messageId": "same",
               "content": {"type": "text", "text": "running"}}),
    );
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call", "toolCallId": "same", "title": "Run",
               "kind": "execute", "status": "pending"}),
    );

    // Assert
    let families = sink
        .typed
        .lock()
        .expect("typed")
        .iter()
        .map(|fact| fact.correlation().clone())
        .collect::<Vec<_>>();
    assert!(
        families
            .iter()
            .any(|correlation| correlation.family == ItemFamily::AgentMessage
                && correlation.source_key == SourceItemKey::AgentNamed("same".to_owned()))
    );
    assert!(
        families
            .iter()
            .any(|correlation| correlation.family == ItemFamily::ToolCall
                && correlation.source_key == SourceItemKey::AgentNamed("same".to_owned()))
    );
}

/// ACP gives one message one id: a tool update between two chunks of the named message
/// `m` does not end it. The typed item keeps its whole text at its first place and
/// completes once, at the turn's end; the flat events stay exactly as they were.
#[test]
fn a_tool_update_between_chunks_of_a_named_message_keeps_it_whole() {
    // Arrange
    let (mut projection, sink) = projection();
    let chunk = |text: &str| {
        json!({"sessionUpdate": "agent_message_chunk", "messageId": "m",
               "content": {"type": "text", "text": text}})
    };

    // Act
    observe(&mut projection, chunk("First "));
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "t", "status": "in_progress"}),
    );
    observe(&mut projection, chunk("second"));
    let typed_before_turn_end = sink.typed.lock().expect("typed").len();
    projection.finish().expect("the turn ends");

    // Assert: the typed message.
    let message = session_event_model::ItemCorrelation {
        family: ItemFamily::AgentMessage,
        source_key: SourceItemKey::AgentNamed("m".to_owned()),
    };
    let typed = sink.typed.lock().expect("typed").clone();
    let of_message = |fact: &&TypedItemFact| *fact.correlation() == message;
    let drafted_texts = typed
        .iter()
        .filter(of_message)
        .filter_map(|fact| match fact {
            TypedItemFact::Drafted {
                body: DraftItemBody::Assistant(AssistantBody::Message { text }),
                ..
            } => Some(text.text().to_owned()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(drafted_texts, ["First ", "First second"]);
    let first_message = typed.iter().position(|fact| of_message(&fact));
    let first_tool = typed
        .iter()
        .position(|fact| fact.correlation().family == ItemFamily::ToolCall);
    assert!(
        first_message < first_tool,
        "the message keeps its first place"
    );
    let completions = typed
        .iter()
        .enumerate()
        .filter(|(_, fact)| of_message(fact) && matches!(fact, TypedItemFact::Completed { .. }))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    assert_eq!(completions.len(), 1, "one completion: {typed:?}");
    assert!(
        completions[0] >= typed_before_turn_end,
        "completed only at the turn's end"
    );

    // Assert: the flat events are the legacy projection's, unchanged.
    let message_item = |text: &str| SessionItem {
        item_id: "m".to_owned(),
        kind: SessionItemKind::AgentMessage,
        text: Some(text.to_owned()),
    };
    assert_eq!(
        *sink.flat.lock().expect("flat"),
        vec![
            SessionEvent::ItemStarted {
                item: message_item("First ")
            },
            SessionEvent::ItemCompleted {
                item_id: "m".to_owned()
            },
            SessionEvent::ItemStarted {
                item: SessionItem {
                    item_id: "t".to_owned(),
                    kind: SessionItemKind::ToolCall {
                        tool_kind: "other".to_owned(),
                        status: ToolCallStatus::InProgress,
                    },
                    text: None,
                }
            },
            SessionEvent::ItemStarted {
                item: message_item("second")
            },
            SessionEvent::ItemCompleted {
                item_id: "m".to_owned()
            },
            SessionEvent::ItemCompleted {
                item_id: "t".to_owned()
            },
        ]
    );
}

/// A long run with large tool results keeps only what its items can show: each record
/// holds its fields cut to their caps with their full sizes, so later partial updates,
/// even after the turn ended, still show the output exactly as from the whole text,
/// while the records hold a small fixed amount however much the agent sent.
#[test]
fn tool_records_keep_only_their_caps_across_turns_and_partial_updates() {
    // Arrange
    const MIB: usize = 1024 * 1024;
    let (mut projection, sink) = projection();
    let output = format!("BEGIN{}END", "o".repeat(2 * MIB));
    let mut sent_bytes = 0;

    // Act: three turns, each a tool with a large command and a large running output that a
    // status-only update then completes.
    for turn in 0..3 {
        let id = format!("t-{turn}");
        let command = format!("echo {}", "c".repeat(MIB));
        sent_bytes += command.len() + output.len();
        observe(
            &mut projection,
            json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": "Run",
                   "kind": "execute", "status": "pending", "rawInput": {"command": command}}),
        );
        observe(
            &mut projection,
            json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": "in_progress",
                   "content": [{"type": "content", "content": {"type": "text", "text": output}}]}),
        );
        let ToolState::Running {
            output_so_far: Some(running),
        } = latest_tool(&sink, &id).state
        else {
            panic!("the running tool shows its latest output");
        };
        assert_eq!(
            running,
            crate::item_size_bounds::bounded_tail(&output, 16 * 1024)
        );
        observe(
            &mut projection,
            json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": "completed"}),
        );
        let finished = latest_tool(&sink, &id);
        assert_eq!(
            finished.state,
            ToolState::Completed {
                output: Some(crate::item_size_bounds::bounded_head_and_tail(
                    &output,
                    48 * 1024,
                    16 * 1024
                )),
                exit_code: None
            }
        );
        assert!(
            matches!(&finished.action, ToolAction::Shell { command: kept, .. }
            if kept.is_cut() && kept.full_bytes().map(|bytes| bytes.get()) == Some(command.len() as u64))
        );
        projection.finish().expect("the turn ends");
    }
    // A late status-only update for the first turn's tool still sees its kept output.
    observe(
        &mut projection,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "t-0", "status": "failed"}),
    );

    // Assert
    assert!(
        matches!(latest_tool(&sink, "t-0").state, ToolState::Failed { output: Some(kept), .. }
        if kept.text().starts_with("BEGIN") && kept.text().ends_with("END")
            && kept.full_bytes().map(|bytes| bytes.get()) == Some(output.len() as u64))
    );
    let retained = projection.retained_tool_bytes();
    assert!(
        retained <= 3 * 96 * 1024,
        "the records hold {retained} bytes of the {sent_bytes} the agent sent"
    );
}

/// A load whose named message grows past the typed text cap across an interruption still
/// loads: each flat segment is accepted as before, and the typed message is cut to D47's
/// first 256 KiB and last 64 KiB of the whole text, marked with its full size. A typed
/// view that refused the message would fail the whole load as history unavailable.
#[test]
fn a_named_message_past_the_cap_across_a_tool_update_still_loads_cut_with_its_size() {
    // Arrange: two 600 KiB chunks of message `m`, a tool update between them.
    const KIB: usize = 1024;
    let first = format!("FIRST{}", "a".repeat(600 * KIB));
    let second = format!("{}LAST", "b".repeat(600 * KIB));
    let chunk = |text: &str| {
        json!({"sessionUpdate": "agent_message_chunk", "messageId": "m",
               "content": {"type": "text", "text": text}})
    };
    let (sender, mut updates) = tokio::sync::mpsc::unbounded_channel();
    for update in [
        chunk(&first),
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "t", "status": "in_progress"}),
        chunk(&second),
    ] {
        sender
            .send(agent_client_protocol::Dispatch::Notification(
                agent_client_protocol::UntypedMessage::new(
                    "session/update",
                    json!({"sessionId": "session", "update": update}),
                )
                .expect("ACP notification"),
            ))
            .expect("queued");
    }
    drop(sender);
    let sink = Arc::new(RecordingSink::default());

    // Act: the production load replay.
    let replayed = crate::owner_session_replay::replay_queued_session_updates(
        "session".to_owned(),
        &mut updates,
        Arc::clone(&sink) as Arc<dyn SessionEventSink>,
        Arc::new(crate::test_behavior::TestProviderBehavior),
        &mut provider_session_machines::ProviderSettingsCatalog::default(),
    );

    // Assert: the load succeeds.
    assert!(replayed.is_ok(), "the history loads");
    // Assert: the flat events are each segment, accepted on its own as before.
    let flat = sink
        .flat
        .lock()
        .expect("flat")
        .iter()
        .map(|event| match event {
            SessionEvent::ItemStarted { item } => format!(
                "started {} {} bytes",
                item.item_id,
                item.text.as_ref().map_or(0, String::len)
            ),
            SessionEvent::ItemCompleted { item_id } => format!("completed {item_id}"),
            other => format!("{other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        flat,
        [
            format!("started m {} bytes", first.len()),
            "completed m".to_owned(),
            "started t 0 bytes".to_owned(),
            format!("started m {} bytes", second.len()),
            "completed m".to_owned(),
            "completed t".to_owned(),
        ]
    );
    // Assert: the typed message is the D47 cut of the whole text, with its full size.
    let message = session_event_model::ItemCorrelation {
        family: ItemFamily::AgentMessage,
        source_key: SourceItemKey::AgentNamed("m".to_owned()),
    };
    let typed = sink.typed.lock().expect("typed").clone();
    let last_text = typed
        .iter()
        .rev()
        .find_map(|fact| match fact {
            TypedItemFact::Drafted {
                correlation,
                body: DraftItemBody::Assistant(AssistantBody::Message { text }),
            } if *correlation == message => Some(text.clone()),
            _ => None,
        })
        .expect("the message is drafted");
    let whole = format!("{first}{second}");
    assert_eq!(
        last_text,
        crate::item_size_bounds::bounded_head_and_tail(
            &whole,
            crate::item_size_bounds::MESSAGE_TEXT_HEAD,
            crate::item_size_bounds::MESSAGE_TEXT_TAIL,
        )
    );
    assert!(last_text.is_cut() && last_text.text().starts_with("FIRST"));
    assert!(last_text.text().ends_with("LAST"));
    assert_eq!(
        last_text.full_bytes().map(|bytes| bytes.get()),
        Some(whole.len() as u64)
    );
    assert_eq!(
        typed
            .iter()
            .filter(|fact| *fact.correlation() == message
                && matches!(fact, TypedItemFact::Completed { .. }))
            .count(),
        1
    );
}

/// The debug drop control (V14's negative control) withholds only the tool's input.
#[test]
fn the_debug_drop_control_withholds_the_input() {
    // Arrange
    let call: AcpToolCall = serde_json::from_value(json!({
        "toolCallId": "t", "title": "Run", "kind": "execute", "status": "pending",
        "rawInput": {"command": "ls"}}))
    .expect("ACP tool call");
    let record = AcpToolCallRecord::started(&call);

    // Act
    let reported = record.body(ToolInputReport::Reported);
    let withheld = record.body(ToolInputReport::WithheldForDebugControl);

    // Assert
    let action = |body: &DraftItemBody| match body {
        DraftItemBody::Assistant(AssistantBody::ToolCall { call }) => call.action.clone(),
        other => panic!("expected a tool call, got {other:?}"),
    };
    assert!(matches!(action(&reported), ToolAction::Shell { .. }));
    assert_eq!(action(&withheld), ToolAction::NotReported);
}

#[path = "provider_finished_tool_test.rs"]
mod finished_tool;

#[path = "provider_usage_test.rs"]
mod usage;
