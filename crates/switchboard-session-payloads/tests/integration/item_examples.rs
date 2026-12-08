use serde_json::json;
use switchboard_session_payloads::{
    AssistantBody, FileChange, FileChangeKind, FileDiff, FileLocation, GroupPlace, Item, ItemBody,
    PlanEntry, PlanEntryPriority, PlanEntryState, RawInput, SessionBody, ToolAction, ToolCall,
    ToolKind, ToolState, UsageAmount, UsageMetric, UsageReading, UsageScope,
};

use super::assert_wire_normalized;
use super::contract_item_fixtures::{cut, fixture_time, item_scenarios, user_message, whole};

fn assistant(id: &str, order: u64, group_id: &str, group_order: u64, body: AssistantBody) -> Item {
    Item {
        id: id.parse().unwrap(),
        turn: Some("turn-a".parse().unwrap()),
        order: order.into(),
        first_seen_at_ms: fixture_time(),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: group_id.parse().unwrap(),
                order: group_order.into(),
            },
            body,
        },
    }
}

fn call(kind: ToolKind, action: ToolAction, state: ToolState) -> ToolCall {
    ToolCall {
        source_name: None,
        kind,
        title: None,
        action,
        state,
        locations: vec![],
        omitted_locations: None,
    }
}

item_scenarios! {
    fn completed_shell_keeps_command_folder_output_and_success(examples) {
        examples.check("shell-completed",
            r#"{"sourceName":{"text":"exec","cut":false},"kind":"execute","title":{"text":"Show directory","cut":false},"action":{"kind":"shell","command":{"text":"pwd","cut":false},"folder":{"text":"/work","cut":false}},"state":{"kind":"completed","output":{"text":"/work","cut":false},"exitCode":0},"locations":[{"path":{"text":"src/lib.rs","cut":false},"line":5}]}"#,
            ToolCall {
                source_name: Some(whole("exec")),
                title: Some(whole("Show directory")),
                locations: vec![FileLocation {
                    path: whole("src/lib.rs"),
                    line: Some(5),
                }],
                ..call(
                    ToolKind::Execute,
                    ToolAction::Shell {
                        command: whole("pwd"),
                        folder: Some(whole("/work")),
                    },
                    ToolState::Completed {
                        output: Some(whole("/work")),
                        exit_code: Some(0),
                    },
                )
            },
        );
    }

    fn file_changes_keep_reported_text_or_just_the_path(examples) {
        examples.check("file-change-old-and-new-and-path-only",
            r#"{"kind":"fileChange","changes":[{"path":{"text":"notes.txt","cut":false},"change":{"kind":"changed"},"diff":{"kind":"texts","old":"before","new":"after"}},{"path":{"text":"new.txt","cut":false},"change":{"kind":"added"}}]}"#,
            ToolAction::FileChange {
                changes: vec![
                    FileChange {
                        path: whole("notes.txt"),
                        change: FileChangeKind::Changed,
                        diff: Some(FileDiff::Texts {
                            old: Some("before".into()),
                            new: "after".into(),
                        }),
                    },
                    FileChange {
                        path: whole("new.txt"),
                        change: FileChangeKind::Added,
                        diff: None,
                    },
                ],
                omitted_changes: None,
            },
        );
    }

    fn unrecognized_tool_preserves_any_raw_json_or_a_size_report(examples) {
        examples.check("raw-opaque-object",
            r#"{"kind":"other","action":{"kind":"other","input":{"kind":"value","value":{"providerOnly":[null,2]}}},"state":{"kind":"pending"},"locations":[]}"#,
            call(
                ToolKind::Other,
                ToolAction::Other {
                    input: RawInput::Value {
                        value: json!({"providerOnly":[null,2]}),
                    },
                },
                ToolState::Pending,
            ),
        );
        examples.check(
            "raw-null",
            r#"{"kind":"other","input":{"kind":"value","value":null}}"#,
            ToolAction::Other {
                input: RawInput::Value { value: json!(null) },
            },
        );
        examples.check(
            "raw-array",
            r#"{"kind":"other","input":{"kind":"value","value":[null,2]}}"#,
            ToolAction::Other {
                input: RawInput::Value {
                    value: json!([null, 2]),
                },
            },
        );
        examples.check(
            "raw-too-large",
            r#"{"kind":"other","input":{"kind":"tooLarge","bytes":"8192"}}"#,
            ToolAction::Other {
                input: RawInput::TooLarge { bytes: 8192.into() },
            },
        );
    }

    fn missing_action_missing_input_and_empty_input_have_distinct_wires(examples) {
        examples.check(
            "action-unreported",
            r#"{"kind":"notReported"}"#,
            ToolAction::NotReported,
        );
        examples.check(
            "raw-input-unreported",
            r#"{"kind":"other","input":{"kind":"notReported"}}"#,
            ToolAction::Other {
                input: RawInput::NotReported,
            },
        );
        examples.check(
            "raw-empty-object",
            r#"{"kind":"other","input":{"kind":"value","value":{}}}"#,
            ToolAction::Other {
                input: RawInput::Value { value: json!({}) },
            },
        );
    }

    fn tool_states_carry_only_their_reported_fields(examples) {
        examples.check("tool-pending", r#"{"kind":"pending"}"#, ToolState::Pending);
        examples.check(
            "tool-running",
            r#"{"kind":"running","outputSoFar":{"text":"checked","cut":false}}"#,
            ToolState::Running {
                output_so_far: Some(whole("checked")),
            },
        );
        examples.check("tool-failed",
            r#"{"kind":"failed","output":{"text":"details","cut":false},"exitCode":17,"message":{"text":"failure","cut":false}}"#,
            ToolState::Failed {
                output: Some(whole("details")),
                exit_code: Some(17),
                message: Some(whole("failure")),
            },
        );
        examples.check(
            "tool-declined",
            r#"{"kind":"declined","message":{"text":"denied","cut":false}}"#,
            ToolState::Declined {
                message: Some(whole("denied")),
            },
        );
        examples.check(
            "completed-error-text",
            r#"{"kind":"completed","output":{"text":"Error: fixture","cut":false}}"#,
            ToolState::Completed {
                output: Some(whole("Error: fixture")),
                exit_code: None,
            },
        );
    }

    fn null_and_absent_output_are_unreported_and_empty_or_cut_output_is_preserved(examples) {
        let absent = ToolState::Completed {
            output: None,
            exit_code: None,
        };
        assert_wire_normalized(
            r#"{"kind":"completed","output":null}"#,
            r#"{"kind":"completed"}"#,
            &absent,
        );
        examples.check("output-absent", r#"{"kind":"completed"}"#, absent);
        examples.check(
            "output-empty",
            r#"{"kind":"completed","output":{"text":"","cut":false}}"#,
            ToolState::Completed {
                output: Some(whole("")),
                exit_code: None,
            },
        );
        examples.check(
            "output-cut",
            r#"{"kind":"completed","output":{"text":"prefix","cut":true,"fullBytes":"655360"}}"#,
            ToolState::Completed {
                output: Some(cut("prefix", 655_360)),
                exit_code: None,
            },
        );
    }

    fn cut_text_cut_diffs_and_counted_locations_say_how_big_they_were(examples) {
        examples.check(
            "message-cut",
            r#"{"kind":"message","text":{"text":"first part and last part","cut":true,"fullBytes":"409600"}}"#,
            AssistantBody::Message {
                text: cut("first part and last part", 409_600),
            },
        );
        examples.check(
            "thinking-cut",
            r#"{"kind":"thinking","text":{"text":"start of thought","cut":true,"fullBytes":"360448"}}"#,
            AssistantBody::Thinking {
                text: cut("start of thought", 360_448),
            },
        );
        examples.check("shell-command-title-and-locations-cut",
            r#"{"kind":"execute","title":{"text":"Run the long","cut":true,"fullBytes":"2048"},"action":{"kind":"shell","command":{"text":"echo start","cut":true,"fullBytes":"20480"}},"state":{"kind":"pending"},"locations":[{"path":{"text":"src/a.rs","cut":false}},{"path":{"text":"deep/","cut":true,"fullBytes":"5000"},"line":3}],"omittedLocations":"37"}"#,
            ToolCall {
                title: Some(cut("Run the long", 2048)),
                locations: vec![
                    FileLocation {
                        path: whole("src/a.rs"),
                        line: None,
                    },
                    FileLocation {
                        path: cut("deep/", 5000),
                        line: Some(3),
                    },
                ],
                omitted_locations: Some(37.into()),
                ..call(
                    ToolKind::Execute,
                    ToolAction::Shell {
                        command: cut("echo start", 20_480),
                        folder: None,
                    },
                    ToolState::Pending,
                )
            },
        );
        examples.check("file-diff-cut",
            r#"{"kind":"fileChange","changes":[{"path":{"text":"small.txt","cut":false},"change":{"kind":"changed"},"diff":{"kind":"unifiedPatch","patch":"-a\n+b"}},{"path":{"text":"large.txt","cut":false},"change":{"kind":"changed"},"diff":{"kind":"cut","bytes":"262144"}}]}"#,
            ToolAction::FileChange {
                changes: vec![
                    FileChange {
                        path: whole("small.txt"),
                        change: FileChangeKind::Changed,
                        diff: Some(FileDiff::UnifiedPatch {
                            patch: "-a\n+b".into(),
                        }),
                    },
                    FileChange {
                        path: whole("large.txt"),
                        change: FileChangeKind::Changed,
                        diff: Some(FileDiff::Cut {
                            bytes: 262_144.into(),
                        }),
                    },
                ],
                omitted_changes: None,
            },
        );
        examples.check("file-change-path-cut-and-changes-omitted",
            r#"{"kind":"fileChange","changes":[{"path":{"text":"deep/","cut":true,"fullBytes":"5000"},"change":{"kind":"added"},"diff":{"kind":"cut","bytes":"70000"}}],"omittedChanges":"1023"}"#,
            ToolAction::FileChange {
                changes: vec![FileChange {
                    path: cut("deep/", 5000),
                    change: FileChangeKind::Added,
                    diff: Some(FileDiff::Cut {
                        bytes: 70_000.into(),
                    }),
                }],
                omitted_changes: Some(1023.into()),
            },
        );
        examples.check("shell-source-name-and-folder-cut",
            r#"{"sourceName":{"text":"exec","cut":true,"fullBytes":"2048"},"kind":"execute","action":{"kind":"shell","command":{"text":"ls","cut":false},"folder":{"text":"/work/","cut":true,"fullBytes":"6000"}},"state":{"kind":"pending"},"locations":[]}"#,
            ToolCall {
                source_name: Some(cut("exec", 2048)),
                ..call(
                    ToolKind::Execute,
                    ToolAction::Shell {
                        command: whole("ls"),
                        folder: Some(cut("/work/", 6000)),
                    },
                    ToolState::Pending,
                )
            },
        );
        examples.check("oversized-notice",
            r#"{"id":"item-big","turn":"turn-a","order":"7","firstSeenAtMs":1700000000000,"body":{"kind":"session","body":{"kind":"oversizedNotice","originalKind":"toolCall","fullBytes":"524288"}}}"#,
            Item {
                id: "item-big".parse().unwrap(),
                turn: Some("turn-a".parse().unwrap()),
                order: 7.into(),
                first_seen_at_ms: fixture_time(),
                body: ItemBody::Session {
                    body: SessionBody::OversizedNotice {
                        original_kind: "toolCall".into(),
                        full_bytes: 524_288.into(),
                    },
                },
            },
        );
    }

    fn assistant_items_keep_their_group_and_a_tool_only_group_is_self_contained(examples) {
        examples.check("two-assistant-groups",
            r#"[{"id":"item-a","turn":"turn-a","order":"1","firstSeenAtMs":1700000000000,"body":{"kind":"assistant","group":{"id":"group-a","order":"1"},"body":{"kind":"message","text":{"text":"hello","cut":false}}}},{"id":"item-b","turn":"turn-a","order":"3","firstSeenAtMs":1700000000000,"body":{"kind":"assistant","group":{"id":"group-b","order":"2"},"body":{"kind":"thinking","text":{"text":"next","cut":false}}}}]"#,
            vec![
                assistant(
                    "item-a",
                    1,
                    "group-a",
                    1,
                    AssistantBody::Message {
                        text: whole("hello"),
                    },
                ),
                assistant(
                    "item-b",
                    3,
                    "group-b",
                    2,
                    AssistantBody::Thinking {
                        text: whole("next"),
                    },
                ),
            ],
        );
        examples.check("tool-only-group",
            r#"{"id":"item-c","turn":"turn-a","order":"4","firstSeenAtMs":1700000000000,"body":{"kind":"assistant","group":{"id":"group-c","order":"4"},"body":{"kind":"toolCall","call":{"kind":"read","action":{"kind":"notReported"},"state":{"kind":"pending"},"locations":[]}}}}"#,
            assistant(
                "item-c",
                4,
                "group-c",
                4,
                AssistantBody::ToolCall {
                    call: Box::new(call(
                        ToolKind::Read,
                        ToolAction::NotReported,
                        ToolState::Pending,
                    )),
                },
            ),
        );
    }

    fn user_message_and_session_notice_have_no_group(examples) {
        examples.check("user-message",
            r#"{"id":"item-a","turn":"turn-a","order":"0","firstSeenAtMs":1700000000000,"body":{"kind":"user","body":{"kind":"message","text":{"text":"go","cut":false},"sender":""}}}"#,
            Item {
                id: "item-a".parse().unwrap(),
                turn: Some("turn-a".parse().unwrap()),
                order: 0.into(),
                first_seen_at_ms: fixture_time(),
                body: ItemBody::User {
                    body: user_message("go", ""),
                },
            },
        );
        examples.check("user-message-sender-filled",
            r#"{"id":"item-s","turn":"turn-a","order":"8","firstSeenAtMs":1700000000000,"body":{"kind":"user","body":{"kind":"message","text":{"text":"go","cut":false},"sender":"fixture-sender"}}}"#,
            Item {
                id: "item-s".parse().unwrap(),
                turn: Some("turn-a".parse().unwrap()),
                order: 8.into(),
                first_seen_at_ms: fixture_time(),
                body: ItemBody::User {
                    body: user_message("go", "fixture-sender"),
                },
            },
        );
        examples.check("session-notice",
            r#"{"id":"notice-a","order":"1","firstSeenAtMs":1700000000000,"body":{"kind":"session","body":{"kind":"notice","text":"opened"}}}"#,
            Item {
                id: "notice-a".parse().unwrap(),
                turn: None,
                order: 1.into(),
                first_seen_at_ms: fixture_time(),
                body: ItemBody::Session {
                    body: SessionBody::Notice {
                        text: "opened".into(),
                    },
                },
            },
        );
        examples.check("session-setting-change",
            r#"{"id":"setting-a","order":"2","firstSeenAtMs":1700000000000,"body":{"kind":"session","body":{"kind":"settingChange","text":"quiet"}}}"#,
            Item {
                id: "setting-a".parse().unwrap(),
                turn: None,
                order: 2.into(),
                first_seen_at_ms: fixture_time(),
                body: ItemBody::Session {
                    body: SessionBody::SettingChange {
                        text: "quiet".into(),
                    },
                },
            },
        );
    }

    fn explicit_other_items_keep_identity_order_turn_and_group(examples) {
        examples.check("other-assistant",
            r#"{"id":"item-a","turn":"turn-a","order":"5","firstSeenAtMs":1700000000000,"body":{"kind":"assistant","group":{"id":"group-a","order":"1"},"body":{"kind":"other","sourceKind":"providerEvent","text":"reported"}}}"#,
            assistant(
                "item-a",
                5,
                "group-a",
                1,
                AssistantBody::Other {
                    source_kind: "providerEvent".into(),
                    text: Some("reported".into()),
                },
            ),
        );
        examples.check("other-session",
            r#"{"id":"item-b","turn":"turn-a","order":"6","firstSeenAtMs":1700000000000,"body":{"kind":"session","body":{"kind":"other","sourceKind":"providerNotice"}}}"#,
            Item {
                id: "item-b".parse().unwrap(),
                turn: Some("turn-a".parse().unwrap()),
                order: 6.into(),
                first_seen_at_ms: fixture_time(),
                body: ItemBody::Session {
                    body: SessionBody::Other {
                        source_kind: "providerNotice".into(),
                        text: None,
                    },
                },
            },
        );
    }

    fn plan_keeps_entry_order_and_usage_keeps_reported_count_or_money(examples) {
        examples.check("ordered-plan",
            r#"{"kind":"plan","entries":[{"text":"read","state":"completed","priority":"high"},{"text":"edit","state":"inProgress","priority":"medium"},{"text":"check","state":"pending","priority":"low"}]}"#,
            AssistantBody::Plan {
                entries: vec![
                    PlanEntry {
                        text: "read".into(),
                        state: PlanEntryState::Completed,
                        priority: Some(PlanEntryPriority::High),
                    },
                    PlanEntry {
                        text: "edit".into(),
                        state: PlanEntryState::InProgress,
                        priority: Some(PlanEntryPriority::Medium),
                    },
                    PlanEntry {
                        text: "check".into(),
                        state: PlanEntryState::Pending,
                        priority: Some(PlanEntryPriority::Low),
                    },
                ],
            },
        );
        examples.check(
            "plan-priority-omitted",
            r#"{"text":"check","state":"pending"}"#,
            PlanEntry {
                text: "check".into(),
                state: PlanEntryState::Pending,
                priority: None,
            },
        );
        examples.check("usage-count",
            r#"{"kind":"usage","reading":{"metric":{"kind":"contextUsed"},"scope":"turn","amount":{"kind":"count","value":"9007199254740993","capacity":"18446744073709551615"}}}"#,
            SessionBody::Usage {
                reading: UsageReading {
                    metric: UsageMetric::ContextUsed,
                    scope: UsageScope::Turn,
                    amount: UsageAmount::Count {
                        value: 9_007_199_254_740_993.into(),
                        capacity: Some(u64::MAX.into()),
                    },
                },
            },
        );
        examples.check("usage-money",
            r#"{"kind":"usage","reading":{"metric":{"kind":"cost"},"scope":"session","amount":{"kind":"money","amount":"0.0400","currency":"USD"}}}"#,
            SessionBody::Usage {
                reading: UsageReading {
                    metric: UsageMetric::Cost,
                    scope: UsageScope::Session,
                    amount: UsageAmount::Money {
                        amount: "0.0400".parse().unwrap(),
                        currency: "USD".parse().unwrap(),
                    },
                },
            },
        );
    }

    fn other_tool_actions_keep_completed_and_failed_output(examples) {
        examples.check("other-tool-completed",
            r#"{"kind":"other","action":{"kind":"other","input":{"kind":"notReported"}},"state":{"kind":"completed","output":{"text":"result","cut":false}},"locations":[]}"#,
            call(
                ToolKind::Other,
                ToolAction::Other {
                    input: RawInput::NotReported,
                },
                ToolState::Completed {
                    output: Some(whole("result")),
                    exit_code: None,
                },
            ),
        );
        examples.check("other-tool-failed",
            r#"{"kind":"other","action":{"kind":"other","input":{"kind":"notReported"}},"state":{"kind":"failed","output":{"text":"details","cut":false}},"locations":[]}"#,
            call(
                ToolKind::Other,
                ToolAction::Other {
                    input: RawInput::NotReported,
                },
                ToolState::Failed {
                    output: Some(whole("details")),
                    exit_code: None,
                    message: None,
                },
            ),
        );
    }
}
