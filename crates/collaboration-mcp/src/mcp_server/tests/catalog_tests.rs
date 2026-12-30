use super::CollaborationMcpServer;

#[test]
fn retired_cancel_tools_and_cli_commands_are_absent() {
    let tools = CollaborationMcpServer::every_endpoint_tools();
    for retired in ["message_cancel", "project_notification_cancel"] {
        assert!(
            tools.iter().all(|tool| tool.name != retired),
            "retired tool {retired} must not be advertised"
        );
    }
    assert_eq!(
        agent_collaboration::refuse_retired_command_group(
            &["message", "cancel", "--help"].map(Into::into)
        ),
        Some(2),
        "message cancel must be rejected by the argument parser"
    );
    assert_eq!(
        agent_collaboration::refuse_retired_command_group(
            &["project", "notification-cancel", "--help"].map(Into::into)
        ),
        Some(2),
        "project notification-cancel must be rejected by the argument parser"
    );
    assert!(tools.iter().any(|tool| tool.name == "installation_show"));
    assert!(tools.iter().any(|tool| tool.name == "conversation_cancel"));
}

/// The old board's tools, excluding names now served with Central's inputs.
const RETIRED_BOARD_TOOLS: [&str; 76] = [
    "request_effects",
    "workstream_create",
    "workstream_rename",
    "workstream_close",
    "task_create",
    "task_update",
    "task_move_workstream",
    "task_set_status",
    "task_link",
    "task_unlink",
    "task_duplicate",
    "task_replace",
    "subtask_add",
    "subtask_check",
    "subtask_uncheck",
    "subtask_move",
    "subtask_remove",
    "work_trail_redact",
    "role_grant",
    "role_release",
    "owner_grant_record",
    "role_replace_lead",
    "role_acknowledge_current",
    "project_publish_plan",
    "project_close",
    "project_describe",
    "fact_record",
    "thread_renew",
    "workstream_show",
    "workstream_list",
    "task_show",
    "task_list",
    "subtask_show",
    "subtask_list",
    "role_show",
    "fact_show",
    "fact_list",
    "intent_show",
    "intent_list",
    "adr_create",
    "adr_transition",
    "adr_show",
    "adr_list",
    "feed_read",
    "view_work",
    "view_card",
    "view_session_context",
    "view_owner",
    "view_lead_load",
    "discovery_search",
    "workspace_create",
    "workspace_archive",
    "workspace_update",
    "workspace_show",
    "repository_attach",
    "repository_detach",
    "repository_list",
    "board_create",
    "board_update",
    "board_show",
    "board_list",
    "board_close",
    "board_archive",
    "project_claim",
    "thread_unresolve",
    "thread_watch",
    "thread_unwatch",
    "project_watch",
    "project_unwatch",
    "thread_refile",
    "thread_participant_list",
    "thread_subscribe",
    "thread_unsubscribe",
    "thread_subscriptions",
    "inbox_workspaces",
    "thread_wait",
];

#[test]
fn thread_show_advertises_only_the_current_read_inputs() {
    let tools = CollaborationMcpServer::every_endpoint_tools();
    let tool = tools
        .iter()
        .find(|tool| tool.name == "thread_show")
        .expect("thread_show catalog entry");
    let required = tool
        .input_schema
        .get("required")
        .and_then(serde_json::Value::as_array)
        .expect("required inputs");
    let properties = tool
        .input_schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .expect("input properties");
    assert_eq!(required.len(), 3);
    assert_eq!(properties.len(), 3);
    for name in ["callerSessionId", "workspaceId", "threadId"] {
        assert!(required.iter().any(|field| field.as_str() == Some(name)));
        assert!(properties.contains_key(name));
    }
    assert_eq!(
        tool.input_schema.get("additionalProperties"),
        Some(&serde_json::Value::Bool(false))
    );
}

/// The legacy automation tools this build no longer carries.
const RETIRED_AUTOMATION_TOOLS: [&str; 23] = [
    "instruction_create",
    "instruction_update",
    "instruction_show",
    "delivery_show",
    "schedule_update",
    "schedule_prepare",
    "run_show",
    "run_summary_retry",
    "run_summary_skip",
    "automation_configure",
    "run_reconcile",
    "delivery_reconcile",
    "operation_show",
    "operation_reconcile",
    "automation_events",
    "delivery_attempts",
    "run_summaries",
    "instruction_list",
    "run_list",
    "delivery_list",
    "revision_list",
    "automation_status",
    "wake_wait_until_first_fire",
];

/// `approval_list` and `approval_decide` left this list under `approvals/R48`: they are served
/// again on `/mcp/coordination` as the parent-session approval tools, over Central.
const RETIRED_MAIL_AND_INTERACTION_TOOLS: [&str; 5] = [
    "message_reply",
    "message_history",
    "router_show",
    "question_list",
    "question_answer",
];

const RETIRED_JOURNAL_TOOLS: [&str; 3] = ["journal_status", "journal_read", "addresses_list"];

#[test]
fn retired_tools_are_absent_from_the_catalog() {
    let tools = CollaborationMcpServer::every_endpoint_tools();
    for retired in RETIRED_AUTOMATION_TOOLS
        .into_iter()
        .chain(RETIRED_BOARD_TOOLS)
        .chain(RETIRED_MAIL_AND_INTERACTION_TOOLS)
        .chain(RETIRED_JOURNAL_TOOLS)
    {
        assert!(
            tools.iter().all(|tool| tool.name != retired),
            "retired tool {retired} must not be advertised"
        );
    }
    assert!(
        tools
            .iter()
            .any(|tool| tool.name == "conversation_operation_show"),
        "the provider conversation operation tools stay"
    );
}

#[tokio::test]
async fn a_retired_tool_gets_the_ordinary_unknown_tool_answer_on_every_endpoint() {
    // Arrange
    let directory = tempfile::tempdir().expect("service directory");
    let api = crate::api_test_harness::ServedApi::tcp(&crate::api_test_harness::api_config(
        crate::api_test_harness::test_identity().build(),
        directory.path(),
    ))
    .await;

    for (index, retired) in RETIRED_AUTOMATION_TOOLS
        .into_iter()
        .chain(RETIRED_BOARD_TOOLS)
        .chain(RETIRED_MAIL_AND_INTERACTION_TOOLS)
        .chain(RETIRED_JOURNAL_TOOLS)
        .enumerate()
    {
        for endpoint in collaboration_protocol::McpEndpoint::ALL {
            // Act
            let (_, answer) = api
                .post_to(
                    endpoint,
                    &serde_json::json!({
                        "jsonrpc":"2.0","id":index,"method":"tools/call",
                        "params":{"name":retired,"arguments":{}}
                    }),
                )
                .await;

            // Assert: the same answer as any name this Router never had.
            let context = format!("{endpoint:?} {retired}: {answer}");
            assert_eq!(answer["error"]["code"], -32602, "{context}");
            assert_eq!(answer["error"]["message"], "tool not found", "{context}");
            assert!(answer["error"].get("data").is_none(), "{context}");
        }
    }
    for endpoint in collaboration_protocol::McpEndpoint::ALL {
        let (_, never_known) = api
            .post_to(
                endpoint,
                &serde_json::json!({
                    "jsonrpc":"2.0","id":99,"method":"tools/call",
                    "params":{"name":"no_such_tool","arguments":{}}
                }),
            )
            .await;
        assert_eq!(never_known["error"]["code"], -32602, "{never_known}");
    }
    api.stop().await;
}

#[test]
fn catalog_has_complete_unique_tools_with_resolvable_schemas() {
    let tools = CollaborationMcpServer::every_endpoint_tools();
    // Includes workspace_sessions_list on the session endpoint.
    assert_eq!(tools.len(), 153);
    let mut names = tools
        .iter()
        .map(|tool| tool.name.as_ref())
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 153);
    for (name, description) in switchboard_coordination_ports::wake_tools::WAKE_TOOLS
        .into_iter()
        .chain(switchboard_coordination_ports::schedule_tools::SCHEDULE_TOOLS)
        .chain(switchboard_coordination_ports::keep_warm_tools::KEEP_WARM_TOOLS)
        .chain(switchboard_coordination_ports::approval_tools::APPROVAL_TOOLS)
    {
        let tool = tools
            .iter()
            .find(|tool| tool.name.as_ref() == name)
            .unwrap();
        assert_eq!(tool.description.as_deref(), Some(description));
    }
    assert!(names.contains(&"notice_cadence_set"));
    assert!(names.contains(&"schedule_import"));
    assert!(names.contains(&"schedule_export"));
    for board_tool in [
        "project_list",
        "deliverable_list",
        "issue_list",
        "role_list",
        "backlog_list",
        "thread_members_list",
        "reference_list",
        "board_search",
        "initiative_list",
        "initiative_show",
        "area_update",
        "area_archive",
        "project_update",
        "project_set_status",
        "deliverable_create",
        "deliverable_update",
        "deliverable_set_status",
        "thread_reopen",
        "initiative_create",
        "initiative_update",
        "initiative_set_status",
        "initiative_set_projects",
        "issue_create",
        "issue_update",
        "issue_set_status",
        "role_project_grant",
        "role_project_release",
        "role_deliverable_grant",
        "role_deliverable_release",
        "dependency_add",
        "dependency_remove",
        "backlog_add",
        "backlog_update",
        "backlog_remove",
        "backlog_close",
        "reference_add",
        "reference_remove",
        "reference_link_add",
        "reference_link_remove",
    ] {
        assert!(names.contains(&board_tool), "{board_tool}");
    }
    assert!(names.contains(&"message_send"));
    assert!(names.contains(&"message_status"));
    assert!(names.contains(&"message_address"));
    assert!(names.contains(&"message_inbox"));
    assert!(names.contains(&"thread_show"));
    assert!(names.contains(&"project_show"));
    assert!(names.contains(&"project_create"));
    assert!(names.contains(&"post_show"));
    assert!(names.contains(&"thread_list"));
    assert!(names.contains(&"post_list"));
    assert!(names.contains(&"post_search"));
    assert!(names.contains(&"work_trail_show"));
    assert!(names.contains(&"thread_resolve"));
    assert!(names.contains(&"thread_leave"));
    assert!(names.contains(&"workspace_list"));
    assert!(names.contains(&"thread_post"));
    assert!(names.contains(&"request_status"));
    assert!(names.contains(&"thread_create"));
    assert!(names.contains(&"thread_join"));
    assert!(names.contains(&"area_list"));
    assert!(names.contains(&"area_create"));
    assert!(names.contains(&"work_trail_add"));
    assert!(names.contains(&"work_trail_propose_owner_decision"));
    assert!(names.contains(&"inbox_fetch"));
    assert!(names.contains(&"inbox_acknowledge"));
    assert!(names.contains(&"conversation_resume"));
    assert!(names.contains(&"installation_show"));
    assert!(names.contains(&"conversation_close"));
    assert!(names.contains(&"conversation_reopen"));
    assert!(names.contains(&"workspace_sessions_list"));
    assert!(names.contains(&"provider_sessions_list"));
    assert!(names.contains(&"provider_session_inspect"));
    for tool in tools {
        let input = serde_json::to_value(&tool.input_schema).expect("input schema JSON");
        jsonschema::validator_for(&input)
            .unwrap_or_else(|error| panic!("{} input schema: {error}", tool.name));
        let output = serde_json::to_value(
            tool.output_schema
                .as_ref()
                .unwrap_or_else(|| panic!("{} output schema", tool.name)),
        )
        .expect("output schema JSON");
        jsonschema::validator_for(&output)
            .unwrap_or_else(|error| panic!("{} output schema: {error}", tool.name));
    }
}

#[test]
fn representative_catalog_descriptions_explain_operation_specific_behavior() {
    let descriptions = CollaborationMcpServer::every_endpoint_tools()
        .into_iter()
        .map(|tool| {
            (
                tool.name.into_owned(),
                tool.description.unwrap_or_default().into_owned(),
            )
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    for description in descriptions.values() {
        assert!(!description.contains("Calls the existing typed"));
        assert!(!description.contains("Undocumented collaboration operation"));
    }
    for (name, required_phrases) in [
        ("endpoints_list", &["Read-only"][..]),
        (
            "conversation_create_and_prompt",
            &["advertised client", "completed turn", "peer reply"][..],
        ),
    ] {
        let description = descriptions
            .get(name)
            .unwrap_or_else(|| panic!("missing tool {name}"));
        for phrase in required_phrases {
            assert!(
                description.contains(phrase),
                "{name} description missing {phrase:?}: {description}"
            );
        }
    }
}

#[tokio::test]
async fn real_tools_list_reports_input_and_output_bytes_separately() {
    use crate::api_test_harness::{ServedApi, api_config, test_identity};

    let directory = tempfile::tempdir().unwrap();
    let config = api_config((test_identity()).build(), directory.path());
    let api = ServedApi::tcp(&config).await;
    let mut tools = Vec::new();
    for endpoint in collaboration_protocol::McpEndpoint::ALL {
        let (status, response) = api
            .post_to(
                endpoint,
                &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
            )
            .await;
        assert!(status.is_success());
        tools.extend(
            response
                .pointer("/result/tools")
                .unwrap()
                .as_array()
                .unwrap()
                .clone(),
        );
    }
    let mut input_bytes = 0;
    let mut output_bytes = 0;
    for tool in &tools {
        let input_size = serde_json::to_vec(&tool["inputSchema"]).unwrap().len();
        input_bytes += input_size;
        output_bytes += serde_json::to_vec(&tool["outputSchema"]).unwrap().len();
        jsonschema::validator_for(&tool["inputSchema"]).expect("all local references resolve");
    }
    assert_eq!(tools.len(), 153);
    println!(
        "tools={} input_bytes={input_bytes} output_bytes={output_bytes}",
        tools.len()
    );
    api.stop().await;
}
