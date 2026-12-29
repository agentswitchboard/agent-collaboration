use super::{BoundedText, ToolAction, ToolState, json, latest_tool, observe, projection};
use switchboard_session_payloads::{LineRange, SearchOver};
#[test]
fn actions_use_structured_inputs() {
    let (mut projection, sink) = projection();
    for (index, (kind, name, input, action)) in [
        (
            "read",
            "Read",
            json!({"path":"a","offset":3,"limit":4}),
            ToolAction::FileRead {
                path: "a".into(),
                lines: Some(LineRange::new(3, 4).unwrap()),
            },
        ),
        (
            "search",
            "Glob",
            json!({"glob":"*.rs"}),
            ToolAction::Search {
                query: "*.rs".into(),
                over: SearchOver::FileNames,
            },
        ),
        (
            "search",
            "Grep",
            json!({"pattern":"fn"}),
            ToolAction::Search {
                query: "fn".into(),
                over: SearchOver::FileContents,
            },
        ),
        (
            "search",
            "WebSearch",
            json!({"query":"acp"}),
            ToolAction::Search {
                query: "acp".into(),
                over: SearchOver::Web,
            },
        ),
        (
            "fetch",
            "Fetch",
            json!({"uri":"https://example.org"}),
            ToolAction::Fetch {
                url: "https://example.org".into(),
            },
        ),
        (
            "other",
            "Task",
            json!({"description":"review"}),
            ToolAction::SubAgent {
                description: Some("review".into()),
                child: None,
            },
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let id = index.to_string();
        observe(
            &mut projection,
            json!({"sessionUpdate":"tool_call","toolCallId":id,"name":name,"kind":kind,"title":"ignored","rawInput":input}),
        );
        assert_eq!(latest_tool(&sink, &id).action, action);
    }
}
#[test]
fn failure_distinguishes_permission_refusal_and_structured_error() {
    let (mut projection, sink) = projection();
    for (id, output) in [
        ("a", json!({"denied":true})),
        ("b", json!({})),
        ("c", json!({"error":{"message":"broken"}})),
        ("d", json!("denied")),
    ] {
        observe(
            &mut projection,
            json!({"sessionUpdate":"tool_call","toolCallId":id,"title":"tool"}),
        );
        if id == "b" {
            projection.record_tool_call_declined(id, None);
        }
        observe(
            &mut projection,
            json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"failed","rawOutput":output}),
        );
    }
    for id in ["a", "b"] {
        assert_eq!(
            latest_tool(&sink, id).state,
            ToolState::Declined { message: None }
        );
    }
    assert!(
        matches!(latest_tool(&sink, "c").state, ToolState::Failed { message: Some(m), .. } if m == BoundedText::whole("broken"))
    );
    assert!(matches!(
        latest_tool(&sink, "d").state,
        ToolState::Failed { message: None, .. }
    ));
}

#[test]
fn location_and_child_use_only_reported_identifiers() {
    let (mut projection, sink) = projection();
    observe(
        &mut projection,
        json!({
        "sessionUpdate":"tool_call","toolCallId":"read","title":"different","kind":"read",
        "locations":[{"path":"reported"}],"rawInput":{"start_line":8,"end_line":10}
        }),
    );
    assert_eq!(
        latest_tool(&sink, "read").action,
        ToolAction::FileRead {
            path: "reported".into(),
            lines: Some(LineRange::new(8, 3).unwrap())
        }
    );
    let child = json!({"machineId":"019f0000-0000-7000-8000-000000000001","sessionId":"child"});
    observe(
        &mut projection,
        json!({
        "sessionUpdate":"tool_call","toolCallId":"sub","title":"ignored","kind":"other",
        "rawInput":{"child_session_id":child,"prompt":"check"}
        }),
    );
    assert_eq!(
        latest_tool(&sink, "sub").action,
        ToolAction::SubAgent {
            description: Some("check".into()),
            child: Some(serde_json::from_value(child).unwrap())
        }
    );
}
