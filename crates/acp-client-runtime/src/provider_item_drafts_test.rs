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
    let ToolAction::FileChange { changes } = &call.action else {
        panic!("expected a file change, got {:?}", call.action);
    };
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].path, "/repo/src/main.rs");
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
