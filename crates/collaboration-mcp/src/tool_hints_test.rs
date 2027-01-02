use super::{TOOL_HINTS, annotate_tools};
use crate::api_test_harness::{ServedApi, api_config, test_identity};
use collaboration_protocol::McpEndpoint;
use rmcp::{
    ServiceExt as _,
    model::{ListToolsResult, Tool},
    transport::StreamableHttpClientTransport,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt as _;

const READ_ONLY: &[&str] = &[
    "endpoints_list",
    "installation_show",
    "sessions_list",
    "session_inspect",
    "provider_sessions_list",
    "provider_session_inspect",
    "conversation_operation_show",
    "conversation_operation_wait",
    "session_read_inspect",
    "session_read_page",
    "session_read_follow",
    "session_read_search",
    "session_read_waiting_approvals",
    "session_read_load_query",
    "session_account_options",
    "session_capabilities",
    "session_files_find",
    "session_side_question_status",
    "session_start_options",
    "session_command_body_range",
    "message_address",
    "message_inbox",
    "message_status",
    "approval_list",
    "approval_read",
    "wake_list",
    "wake_show",
    "wake_operation_show",
    "wake_delivery_list",
    "wake_delivery_show",
    "wake_wait_first_fire",
    "schedule_show_instruction",
    "schedule_list_instructions",
    "schedule_list_instruction_revisions",
    "schedule_export",
    "schedule_list",
    "schedule_show",
    "schedule_run_show",
    "schedule_runs_list",
    "keep_warm_list",
    "keep_warm_effective",
    "workspace_list",
    "workspace_sessions_list",
    "area_list",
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
    "project_show",
    "thread_list",
    "thread_show",
    "post_list",
    "post_search",
    "post_show",
    "work_trail_show",
    "inbox_fetch",
    "request_status",
];

const ONLY_ADDS_INSIDE: &[&str] = &[
    "area_create",
    "project_create",
    "deliverable_create",
    "initiative_create",
    "issue_create",
    "thread_create",
    "thread_post",
    "work_trail_propose_owner_decision",
    "backlog_add",
    "dependency_add",
    "reference_add",
    "reference_link_add",
    "session_command_stage_append",
];

const ONLY_ADDS_REACHING_AN_AGENT: &[&str] = &[
    "conversation_create",
    "conversation_load",
    "conversation_resume",
    "session_read_load",
    "session_side_fork",
    "session_side_keep",
    "session_side_question",
    "session_command_stage_begin",
    "events_observe",
];

const DESTRUCTIVE_INSIDE: &[&str] = &[
    "approval_pass_on",
    "session_command_status",
    "role_project_grant",
    "role_deliverable_grant",
    "work_trail_add",
    "session_rename",
    "conversation_operation_reconcile",
    "wake_delivery_reconcile",
    "wake_delivery_discard",
    "wake_discard_delivery",
    "session_command_stage_cancel",
    "notice_cadence_set",
    "keep_warm_set",
    "keep_warm_toggle",
    "keep_warm_clear",
    "wake_cancel",
    "wake_pause",
    "schedule_disable",
    "schedule_create_instruction",
    "schedule_update_instruction_template",
    "schedule_import",
    "schedule_update_timing",
    "schedule_update_timeout",
    "area_update",
    "area_archive",
    "project_update",
    "project_set_status",
    "deliverable_update",
    "deliverable_set_status",
    "thread_reopen",
    "initiative_update",
    "initiative_set_status",
    "initiative_set_projects",
    "issue_update",
    "issue_set_status",
    "thread_resolve",
    "thread_join",
    "thread_leave",
    "backlog_update",
    "backlog_close",
    "backlog_remove",
    "dependency_remove",
    "reference_remove",
    "reference_link_remove",
    "role_project_release",
    "role_deliverable_release",
    "inbox_acknowledge",
];

const DESTRUCTIVE_AND_OPEN_WORLD: &[&str] = &[
    "conversation_prompt",
    "conversation_create_and_prompt",
    "session_command_submit",
    "session_command_stage_finalize",
    "message_send",
    "session_side_dispose",
    "session_side_status",
    "session_side_question_cancel",
    "session_account_switch",
    "session_settings_change",
    "conversation_settings_set",
    "conversation_settings_accept",
    "conversation_cancel",
    "conversation_close",
    "conversation_reopen",
    "turn_interrupt",
    "wake_send",
    "wake_resume",
    "wake_retry_delivery",
    "schedule_create",
    "schedule_enable",
    "schedule_update_instruction",
    "approval_decide",
];

fn expected_annotations() -> BTreeMap<&'static str, Value> {
    let mut expected = BTreeMap::new();
    for (names, read_only, destructive, open_world) in [
        (READ_ONLY, true, false, false),
        (ONLY_ADDS_INSIDE, false, false, false),
        (ONLY_ADDS_REACHING_AN_AGENT, false, false, true),
        (DESTRUCTIVE_INSIDE, false, true, false),
        (DESTRUCTIVE_AND_OPEN_WORLD, false, true, true),
    ] {
        for &name in names {
            let hints = json!({
                "readOnlyHint": read_only,
                "destructiveHint": destructive,
                "openWorldHint": open_world,
            });
            assert!(
                expected.insert(name, hints).is_none(),
                "duplicate expectation for {name}"
            );
        }
    }
    expected
}

#[tokio::test]
async fn all_three_http_catalogs_declare_the_effects_of_every_served_tool() {
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let config = api_config(test_identity().build(), directory.path());
    let api = ServedApi::tcp(&config).await;
    let expected = expected_annotations();
    let mut served = BTreeSet::new();

    for endpoint in McpEndpoint::ALL {
        let (status, response) = api
            .post_to(
                endpoint,
                &json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
            )
            .await;
        assert!(status.is_success(), "{endpoint:?} tools/list: {status}");
        let tools = response["result"]["tools"].as_array().unwrap();
        let url = format!("{}?schemaPatterns=re2", api.url(endpoint));
        let client = ().serve(StreamableHttpClientTransport::from_uri(url)).await.unwrap();
        let re2 = client.list_all_tools().await.unwrap();
        client.cancel().await.unwrap();
        assert_eq!(re2.len(), tools.len());
        for (tool, rewritten) in tools.iter().zip(re2) {
            let name = tool["name"].as_str().unwrap();
            assert!(served.insert(name.to_owned()), "duplicate tool {name}");
            assert_eq!(
                Some(&tool["annotations"]),
                expected.get(name),
                "{endpoint:?} {name}"
            );
            assert_eq!(rewritten.name, name);
            assert_eq!(
                serde_json::to_value(rewritten.annotations).unwrap(),
                tool["annotations"],
                "RE2 {name}"
            );
        }
    }
    api.stop().await;

    assert_eq!(served.len(), 155);
    assert_eq!(served.len(), expected.len());
    assert_eq!(served.len(), TOOL_HINTS.len());
    for (name, ..) in TOOL_HINTS {
        assert!(served.contains(*name), "unused tool hints for {name}");
    }
}

#[test]
fn an_unclassified_tool_remains_listed_without_annotations() {
    let mut tools = [Tool::new(
        "future_tool",
        "Unclassified",
        serde_json::Map::new(),
    )];

    annotate_tools(&mut tools);

    let listed = serde_json::to_value(ListToolsResult::with_all_items(Vec::from(tools))).unwrap();
    assert_eq!(listed["tools"][0]["name"], "future_tool");
    assert!(listed["tools"][0].get("annotations").is_none());
}
