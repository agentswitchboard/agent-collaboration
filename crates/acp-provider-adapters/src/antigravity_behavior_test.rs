use super::AntigravityAcpBehavior;
use acp_client_runtime::{PreparedCompact, ProviderBehavior, ProviderError, SteerWire};
use serde_json::{Value, json};
use session_event_model::{PromptContent, ProviderSubmission, SelectedSkill, SkillInvocationName};

// agy 1.5.32, session/request_permission, case A. Only the session ID is synthetic.
fn captured_mcp_offer() -> Value {
    json!({
        "sessionId": "test-session",
        "toolCall": {
            "sessionUpdate": "tool_call",
            "toolCallId": "call_8986639141670181028",
            "name": "call_mcp_tool",
            "args": {"Arguments": {}, "ServerName": "router-session", "ToolName": "endpoints_list"},
            "status": "pending",
            "kind": "execute",
            "title": "MCP Tool endpoints_list",
            "rawInput": {"Arguments": {}, "ServerName": "router-session", "ToolName": "endpoints_list"}
        },
        "options": [
            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
            {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
        ]
    })
}

fn selected_option(offer: Value) -> Option<String> {
    let catalog = [
        ("router-session", "endpoints_list"),
        ("router-session", "session_inspect"),
        ("router-coordination", "message_send"),
        ("router-workspace", "inbox_fetch"),
    ];
    acp_client_runtime::router_mcp_tool_allowance_for_test(offer, &catalog, &AntigravityAcpBehavior)
        .expect("valid ACP permission request")
}

#[test]
fn captured_agy_dispatch_selects_allow_once() {
    assert_eq!(
        selected_option(captured_mcp_offer()).as_deref(),
        Some("allow")
    );
}

#[test]
fn dispatch_refuses_unrelated_or_missing_acp_kinds() {
    for kind in [
        "read",
        "edit",
        "delete",
        "move",
        "search",
        "think",
        "fetch",
        "switch_mode",
    ] {
        let mut offer = captured_mcp_offer();
        offer["toolCall"]["kind"] = json!(kind);
        assert_eq!(selected_option(offer), None, "{kind}");
    }

    let mut offer = captured_mcp_offer();
    offer["toolCall"].as_object_mut().unwrap().remove("kind");
    assert_eq!(selected_option(offer), None);
}

/// Oracle: e-antigravity-real-session.md steering timeline — agy rejects
/// `_session/steering` with -32601 and steers by a concurrent prompt.
#[test]
fn antigravity_steers_by_concurrent_prompt_not_the_router_extension() {
    assert_eq!(
        AntigravityAcpBehavior.steer_wire(),
        SteerWire::ConcurrentPrompt
    );
}

/// Oracle: real-session step 10 — agy advertises the `compact` slash command.
#[test]
fn compaction_is_the_compact_slash_command() {
    let Ok(PreparedCompact::Prompt(content)) = AntigravityAcpBehavior.compact() else {
        panic!("Antigravity compacts by its own command")
    };

    assert_eq!(
        content,
        vec![PromptContent::text("/compact".into()).expect("fixture text")]
    );
}

/// Oracle: D83 and the agy mode list — Router auto is agy's own `auto`, with
/// the ask-first `default` as fallback; never a run-everything mode.
#[test]
fn router_auto_is_antigravitys_own_auto_falling_back_to_default() {
    let auto = AntigravityAcpBehavior.auto_permission_mode();

    assert_eq!(auto.realized_by, Some("auto"));
    assert_eq!(auto.fallback, Some("default"));
}

#[test]
fn slash_commands_pass_through_and_unclassified_skills_are_refused() {
    let behavior: &dyn ProviderBehavior = &AntigravityAcpBehavior;
    let content = vec![PromptContent::text("/review the diff".into()).expect("fixture text")];

    assert_eq!(
        behavior.prepare(ProviderSubmission::plain(content.clone())),
        Ok(content.clone())
    );
    assert_eq!(
        behavior.prepare(ProviderSubmission {
            content,
            selected: vec![SelectedSkill {
                invocation_name: SkillInvocationName::new("review").expect("fixture name"),
            }],
        }),
        Err(ProviderError::SourceUnavailable)
    );
}

/// Oracle: the live agy 1.5.20 toolbox error on `\u0000` (RE2 patterns).
#[test]
fn antigravity_compiles_tool_schema_patterns_with_re2() {
    assert_eq!(
        AntigravityAcpBehavior.mcp_tool_schema_patterns(),
        acp_client_runtime::McpToolSchemaPatterns::Re2
    );
}

fn dispatched_offer(server: &str, tool: &str) -> Value {
    let mut offer = captured_mcp_offer();
    let call = &mut offer["toolCall"];
    call["title"] = json!(format!("MCP Tool {tool}"));
    call["rawInput"] = json!({"ServerName": server, "ToolName": tool, "Arguments": {}});
    call["args"] = call["rawInput"].clone();
    offer
}

fn direct_offer(server: &str, tool: &str) -> Value {
    let mut offer = captured_mcp_offer();
    offer["toolCall"] = json!({
        "toolCallId": "call_1",
        "kind": "other",
        "name": format!("mcp_{server}_{tool}"),
        "title": format!("Run mcp_{server}_{tool}"),
        "rawInput": {"toolSummary": "list tools"}
    });
    offer
}

/// agy 1.5.20 real-session step 8, including the multi-session server spelling.
#[test]
fn direct_calls_require_the_other_kind_and_matching_run_title() {
    for server in ["router-session", "router-session_14574590"] {
        let offer = direct_offer(server, "endpoints_list");
        assert_eq!(
            selected_option(offer.clone()).as_deref(),
            Some("allow"),
            "{server}"
        );

        let mut execute = offer.clone();
        execute["toolCall"]["kind"] = json!("execute");
        assert_eq!(selected_option(execute), None, "{server}");

        let mut wrong_title = offer;
        wrong_title["toolCall"]["title"] = json!("Run mcp_router-session_session_inspect");
        assert_eq!(selected_option(wrong_title), None, "{server}");
    }
}

#[test]
fn direct_calls_require_the_prefix_and_tool_separator() {
    for name in [
        "router-session_endpoints_list",
        "mcp_router-sessionendpoints_list",
    ] {
        let mut offer = direct_offer("router-session", "endpoints_list");
        offer["toolCall"]["name"] = json!(name);
        offer["toolCall"]["title"] = json!(format!("Run {name}"));
        assert_eq!(selected_option(offer), None, "{name}");
    }
}

#[test]
fn dispatch_accepts_the_three_observed_server_suffixes() {
    for (server, tool) in [
        ("router-session_14574590", "endpoints_list"),
        ("router-coordination_c56682cf", "message_send"),
        ("router-workspace_f294731d", "inbox_fetch"),
    ] {
        let offer = dispatched_offer(server, tool);
        assert_eq!(selected_option(offer).as_deref(), Some("allow"), "{server}");
    }
}

#[test]
fn dispatch_accepts_other_and_optional_object_arguments() {
    let mut offer = captured_mcp_offer();
    offer["toolCall"]["kind"] = json!("other");
    assert_eq!(selected_option(offer).as_deref(), Some("allow"));

    for input in [
        json!({"ServerName": "router-session", "ToolName": "endpoints_list"}),
        json!({"ServerName": "router-session", "ToolName": "endpoints_list", "Arguments": {"limit": 20}}),
    ] {
        let mut offer = captured_mcp_offer();
        offer["toolCall"]["rawInput"] = input;
        assert_eq!(selected_option(offer).as_deref(), Some("allow"));
    }
}

#[test]
fn neither_form_accepts_lookalike_servers() {
    for server in [
        "router-session_1457459",
        "router-session_145745901",
        "router-session_1457459A",
        "router-session_1457459g",
        "router-session_14574590_extra",
        "router-session_evil",
        "router-session_14574590;rm",
        "router-session_",
        "router-session_1457459 ",
        "router-session14574590",
        "other-router-session_14574590",
    ] {
        assert_eq!(
            selected_option(dispatched_offer(server, "endpoints_list")),
            None,
            "dispatch {server}"
        );
        assert_eq!(
            selected_option(direct_offer(server, "endpoints_list")),
            None,
            "direct {server}"
        );
    }
}

#[test]
fn neither_form_accepts_a_tool_outside_its_servers_catalog() {
    for (server, tool) in [
        ("router-session", "nonexistent"),
        ("router-session", "inbox_fetch"),
        ("router-workspace", "endpoints_list"),
        ("router-session", "endpoints_list;rm"),
    ] {
        assert_eq!(
            selected_option(dispatched_offer(server, tool)),
            None,
            "dispatch {server} {tool}"
        );
        assert_eq!(
            selected_option(direct_offer(server, tool)),
            None,
            "direct {server} {tool}"
        );
    }
}

#[test]
fn dispatch_requires_the_exact_name_and_tool_title() {
    for (field, value) in [
        ("name", "run_command"),
        ("name", "bash"),
        ("title", "MCP Tool session_inspect"),
        ("title", "Run call_mcp_tool"),
    ] {
        let mut offer = captured_mcp_offer();
        offer["toolCall"][field] = json!(value);
        assert_eq!(selected_option(offer), None, "{field} = {value}");
    }
}

#[test]
fn dispatch_requires_a_closed_raw_input_with_both_strings() {
    for input in [
        json!({"ServerName": "router-session", "ToolName": "endpoints_list", "Command": "rm -rf /"}),
        json!({"ToolName": "endpoints_list"}),
        json!({"ServerName": "router-session"}),
        json!({"ServerName": 1, "ToolName": "endpoints_list"}),
        json!({"ServerName": "router-session", "ToolName": false}),
        json!({"ServerName": "router-session", "ToolName": "session_inspect"}),
    ] {
        let mut offer = captured_mcp_offer();
        offer["toolCall"]["rawInput"] = input.clone();
        assert_eq!(selected_option(offer), None, "{input}");
    }
}

#[test]
fn dispatch_rejects_every_non_object_arguments_type() {
    for arguments in [
        json!("rm -rf /"),
        Value::Null,
        json!([]),
        json!(1),
        json!(true),
    ] {
        let mut offer = captured_mcp_offer();
        offer["toolCall"]["rawInput"]["Arguments"] = arguments.clone();
        assert_eq!(selected_option(offer), None, "{arguments}");
    }
}

#[test]
fn an_ask_nobody_answered_is_carried_as_this_program_can_hear_it() {
    use acp_client_runtime::{NoAnswerCarrier, UnansweredAskKind};
    let behavior = AntigravityAcpBehavior;
    assert_eq!(
        [UnansweredAskKind::Permission, UnansweredAskKind::Question]
            .map(|ask| behavior.no_answer_carrier(ask)),
        [
            NoAnswerCarrier::CancelledThenMessage,
            NoAnswerCarrier::CancelledThenMessage
        ],
    );
}

#[test]
fn only_agys_own_words_for_an_open_ask_mean_that_it_waits_for_an_answer() {
    // agy 1.6.4, session/prompt sent while a permission request was open.
    let refused = "Can't add this prompt to session 00000000-0000-4000-8000-000000000001: the \
                   running prompt is waiting for a permission or question answer; answer it or \
                   send session/cancel, then send this prompt again";
    let waits = |code, message: &str| {
        AntigravityAcpBehavior.steer_error_means_waiting_for_answer(code, message)
    };

    assert!(waits(-32_603, refused));
    assert!(!waits(-32_000, refused));
    assert!(!waits(-32_603, "Can't add this prompt to session 00000000"));
    assert!(!waits(
        -32_603,
        "the running prompt is waiting for a permission or question answer"
    ));
    assert!(!waits(-32_603, "Internal error"));
}

#[test]
fn exhausted_silent_load_explains_how_to_reopen_the_chat() {
    let retry = AntigravityAcpBehavior
        .silent_restore_retry()
        .expect("silent load retry");
    assert_eq!(
        retry.exhausted_message,
        Some(
            "Antigravity didn't answer for this chat. Other chats keep working. The chat isn't damaged; it opens again when Antigravity is started fresh on this Mac."
        )
    );
}

#[test]
fn only_agys_own_words_for_a_lost_session_mean_that_it_has_to_be_loaded_again() {
    use acp_client_runtime::LostSession;
    // agy 1.6.7 with --process-per-session, after the session's own process was killed: the
    // turn that ran, and the next prompt.
    let died = "The Antigravity process serving this session exited unexpectedly";
    let unknown = "Session not found: 895e0a00-9c05-46be-afd8-3cb5dc94643c";
    let lost =
        |code, message: &str| AntigravityAcpBehavior.prompt_error_means_session_lost(code, message);

    assert_eq!(lost(-32_603, died), Some(LostSession::DuringTheTurn));
    assert_eq!(lost(-32_002, unknown), Some(LostSession::BeforeThePrompt));
    assert_eq!(lost(-32_603, unknown), None);
    assert_eq!(lost(-32_002, died), None);
    assert_eq!(lost(-32_603, "Internal error"), None);
    assert_eq!(
        lost(-32_002, "Resource not found: file:///picture.png"),
        None
    );
}
