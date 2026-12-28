//! Typed results follow the call. Flat completions still follow the turn.
use super::*;

fn start(status: &str) -> Value {
    json!({"sessionUpdate":"tool_call","toolCallId":"tool","title":"Run",
           "kind":"execute","status":status})
}

fn update(status: &str) -> Value {
    json!({"sessionUpdate":"tool_call_update","toolCallId":"tool","status":status})
}

fn completions(sink: &RecordingSink) -> usize {
    sink.typed
        .lock()
        .unwrap()
        .iter()
        .filter(|fact| matches!(fact, TypedItemFact::Completed { .. }))
        .count()
}

fn assert_final_update(prior: &[Value], final_update: Value, status: &str) {
    let (mut projection, sink) = projection();
    for note in prior {
        observe(&mut projection, note.clone());
        assert_eq!(completions(&sink), 0);
    }

    observe(&mut projection, final_update.clone());
    {
        let facts = sink.typed.lock().unwrap();
        let [
            ..,
            TypedItemFact::Drafted { correlation, .. },
            TypedItemFact::Completed { correlation: ended },
        ] = facts.as_slice()
        else {
            panic!("the final draft must be followed by its completion: {facts:?}")
        };
        assert_eq!(correlation, ended);
        assert_eq!(ended.family, ItemFamily::ToolCall);
        assert_eq!(ended.source_key, SourceItemKey::AgentNamed("tool".into()));
    }
    assert!(matches!(
        (status, latest_tool(&sink, "tool").state),
        ("completed", ToolState::Completed { .. }) | ("failed", ToolState::Failed { .. })
    ));
    assert_eq!(completions(&sink), 1);
    assert!(
        sink.flat
            .lock()
            .unwrap()
            .iter()
            .all(|event| !matches!(event, SessionEvent::ItemCompleted { .. }))
    );

    observe(&mut projection, final_update);
    projection.finish().unwrap();
    assert_eq!(completions(&sink), 1);
    assert!(
        matches!(sink.flat.lock().unwrap().last(), Some(SessionEvent::ItemCompleted { item_id }) if item_id == "tool")
    );
}

#[test]
fn a_final_update_completes_the_typed_call_in_the_open_turn() {
    for status in ["completed", "failed"] {
        assert_final_update(
            &[start("pending"), update("in_progress")],
            update(status),
            status,
        );
    }
}

#[test]
fn an_already_final_call_or_unannounced_update_completes_at_once() {
    for status in ["completed", "failed"] {
        assert_final_update(&[], start(status), status);
        assert_final_update(&[], update(status), status);
    }
}

#[test]
fn late_fields_change_the_result_but_only_another_final_status_can_replace_it() {
    let (mut projection, sink) = projection();
    observe(&mut projection, start("completed"));
    for (status, text) in [("in_progress", "more"), ("pending", "latest")] {
        observe(
            &mut projection,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"tool",
            "status":status,"rawOutput":text}),
        );
        assert_eq!(
            latest_tool(&sink, "tool").state,
            ToolState::Completed {
                output: Some(BoundedText::whole(text)),
                exit_code: None,
            }
        );
    }
    observe(&mut projection, update("failed"));
    assert!(
        matches!(latest_tool(&sink,"tool").state, ToolState::Failed { output: Some(text), .. } if text.text() == "latest")
    );
    observe(&mut projection, update("completed"));
    assert!(
        matches!(latest_tool(&sink,"tool").state, ToolState::Completed { output: Some(text), .. } if text.text() == "latest")
    );
    assert_eq!(completions(&sink), 1);
}

#[test]
fn a_call_without_a_terminal_status_still_completes_at_turn_end() {
    let (mut projection, sink) = projection();
    observe(&mut projection, start("in_progress"));
    assert_eq!(completions(&sink), 0);
    projection.finish().unwrap();
    assert_eq!(completions(&sink), 1);
}

#[test]
fn a_repeated_whole_call_keeps_the_typed_result_and_reports_the_raw_flat_status() {
    let (mut projection, sink) = projection();
    observe(&mut projection, start("failed"));
    observe(
        &mut projection,
        json!({"sessionUpdate":"tool_call","toolCallId":"tool",
        "kind":"execute","status":"in_progress","title":"Retry report","rawOutput":"late"}),
    );

    let call = latest_tool(&sink, "tool");
    assert_eq!(call.title, Some(BoundedText::whole("Retry report")));
    assert!(
        matches!(call.state, ToolState::Failed { output: Some(text), .. } if text.text() == "late")
    );
    assert!(matches!(
        sink.flat.lock().unwrap().last(),
        Some(SessionEvent::ItemUpdated {
            item: SessionItem {
                kind: SessionItemKind::ToolCall {
                    status: ToolCallStatus::InProgress,
                    ..
                },
                ..
            }
        })
    ));
    observe(&mut projection, start("completed"));
    assert!(matches!(
        latest_tool(&sink, "tool").state,
        ToolState::Completed { .. }
    ));
    projection.finish().unwrap();
    assert_eq!(completions(&sink), 1);
}
