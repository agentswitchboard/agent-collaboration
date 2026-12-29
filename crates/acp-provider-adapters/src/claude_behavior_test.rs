use super::{ClaudeAcpBehavior, ClaudeSkillSource};
use acp_client_runtime::{
    CompactionTrigger, PreparedCompact, ProviderBehavior, ProviderCommand, ProviderError,
    ProviderUpdate,
};
use serde_json::{Value, json};
use session_event_model::{
    PromptContent, ProviderSubmission, SelectedSkill, SkillInvocationName, SkillSourceError,
    SkillView, ToolCallStatus,
};

#[test]
fn initialization_authentication_retains_claudes_existing_launch_context() {
    for source in [
        ClaudeSkillSource::Annotated,
        ClaudeSkillSource::Unavailable(SkillSourceError::UnestablishedClassification),
    ] {
        assert_eq!(
            ClaudeAcpBehavior::new(source).initialization_authentication(),
            acp_client_runtime::ProviderInitializationAuthentication::NotRequested
        );
    }
}

#[test]
fn claude_splits_at_last_selected_token_and_puts_command_after_images() {
    let behavior = ClaudeAcpBehavior::new(ClaudeSkillSource::Annotated);
    let image = PromptContent::image("image/png".into(), "aGVsbG8=".into(), None).expect("image");
    let content = vec![
        PromptContent::text("前置 $review earlier\n$review\targs  ".into()).expect("text"),
        image.clone(),
    ];
    let selected = vec![SelectedSkill {
        invocation_name: SkillInvocationName::new("review").expect("name"),
    }];
    assert_eq!(
        behavior
            .prepare(ProviderSubmission { content, selected })
            .expect("prepared"),
        vec![
            PromptContent::text("前置 $review earlier\n".into()).expect("prefix"),
            image,
            PromptContent::text("/review\targs  ".into()).expect("final command")
        ]
    );
    assert_eq!(
        behavior.compact().expect("compact"),
        PreparedCompact::Prompt(vec![
            PromptContent::text("/compact".into()).expect("command")
        ])
    );
}

#[test]
fn claude_annotated_empty_differs_from_pending_and_failure() {
    let behavior = ClaudeAcpBehavior::new(ClaudeSkillSource::Annotated);
    assert_eq!(
        behavior
            .observe(ProviderUpdate::SessionAdmitted)
            .expect("admission")
            .skill_view,
        Some(SkillView::Unknown)
    );
    let command = ProviderCommand {
        invocation_name: "plugin:review".into(),
        description: "Review changes".into(),
        input_hint: None,
        metadata: Some(json!({"codexRouter":{"kind":"skill"}})),
    };
    let facts = behavior
        .observe(ProviderUpdate::Commands {
            commands: vec![command],
            metadata: Some(json!({"codexRouter":{"skillStatus":"available"}})),
        })
        .expect("metadata");
    let Some(SkillView::Available { skills, errors }) = facts.skill_view else {
        panic!("available");
    };
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].invocation_name.as_str(), "plugin:review");
    assert!(errors.is_empty());
    let unavailable = ClaudeAcpBehavior::new(ClaudeSkillSource::Unavailable(
        SkillSourceError::UnqualifiedLaunch,
    ));
    assert_eq!(
        unavailable
            .observe(ProviderUpdate::SessionAdmitted)
            .expect("source")
            .skill_view,
        Some(SkillView::Unavailable(SkillSourceError::UnqualifiedLaunch))
    );
    assert_eq!(unavailable.compact(), Err(ProviderError::Unsupported));
}

#[test]
fn claude_compaction_marker_uses_version_trigger_tool_id_and_status() {
    let behavior = ClaudeAcpBehavior::new(ClaudeSkillSource::Annotated);
    for (metadata, trigger) in [
        (
            json!({"contextCompaction":{"version":1}}),
            CompactionTrigger::Unlabelled,
        ),
        (
            json!({"contextCompaction":{"version":1,"trigger":"manual"}}),
            CompactionTrigger::Manual,
        ),
        (
            json!({"contextCompaction":{"version":1,"trigger":"automatic"}}),
            CompactionTrigger::Automatic,
        ),
    ] {
        let hint = behavior
            .observe(ProviderUpdate::ToolStatus {
                tool_id: "compact-1".into(),
                status: ToolCallStatus::Completed,
                metadata: Some(metadata),
            })
            .expect("decoded marker")
            .compaction
            .expect("hint");
        assert_eq!(
            (hint.tool_id.as_str(), hint.status, hint.trigger),
            ("compact-1", ToolCallStatus::Completed, trigger)
        );
    }
    assert!(
        behavior
            .observe(ProviderUpdate::ToolStatus {
                tool_id: "compact-1".into(),
                status: ToolCallStatus::Completed,
                metadata: Some(json!({"contextCompaction":{"version":2}}))
            })
            .is_err()
    );
    assert!(
        behavior
            .observe(ProviderUpdate::ToolStatus {
                tool_id: "compact-1".into(),
                status: ToolCallStatus::Completed,
                metadata: None
            })
            .expect("no marker")
            .compaction
            .is_none()
    );
}

#[test]
fn malformed_annotation_containers_report_errors_without_hiding_valid_rows() {
    let behavior = ClaudeAcpBehavior::new(ClaudeSkillSource::Annotated);
    let valid = ProviderCommand {
        invocation_name: "review".into(),
        description: "Review".into(),
        input_hint: None,
        metadata: Some(json!({"codexRouter":{"kind":"skill"}})),
    };
    for malformed in [json!({"codexRouter":true}), json!(false)] {
        let invalid = ProviderCommand {
            invocation_name: "invalid".into(),
            description: "Invalid".into(),
            input_hint: None,
            metadata: Some(malformed.clone()),
        };
        let facts = behavior
            .observe(ProviderUpdate::Commands {
                commands: vec![valid.clone(), invalid],
                metadata: Some(json!({"codexRouter":{"skillStatus":"available"}})),
            })
            .expect("row errors are data");
        let Some(SkillView::Available { skills, errors }) = facts.skill_view else {
            panic!("valid source view");
        };
        assert_eq!(skills.len(), 1);
        assert_eq!(errors.len(), 1);
        assert_eq!(
            errors[0].reason,
            session_event_model::SkillRowErrorReason::MalformedMetadata
        );
        assert_eq!(
            behavior
                .observe(ProviderUpdate::Commands {
                    commands: vec![valid.clone()],
                    metadata: Some(malformed)
                })
                .expect("source failure data")
                .skill_view,
            Some(SkillView::Unavailable(SkillSourceError::MalformedMetadata))
        );
    }
}

#[test]
fn workspace_plugins_are_per_session_and_independent_of_auto_permissions() {
    let behavior = ClaudeAcpBehavior::new(ClaudeSkillSource::Annotated);
    let mut roots = acp_client_runtime::SessionWorkRoots {
        roots: vec!["/scratch/s".into()],
        ..Default::default()
    };
    let first = "/router/workspace-plugins/019abcde-f001-7a23-8b45-6789abcdef21";
    let second = "/router/workspace-plugins/019abcde-f001-7a23-8b45-6789abcdef22";
    let first_session = behavior.session_new_meta(&roots, &[first.into()]);
    roots.router_auto = true;
    let second_session = behavior.session_new_meta(&roots, &[second.into()]);
    let unbound_session = behavior.session_new_meta(&roots, &[]);

    assert_eq!(
        first_session.map(serde_json::Value::Object),
        Some(json!({
            "claudeCode": {"options": {"plugins": [{"type": "local", "path": first}]}}
        })),
    );
    let auto = json!({
        "startMode": "auto",
        "workRootSettings": {"permissions": {"additionalDirectories": ["/scratch/s"]}}
    });
    assert_eq!(
        second_session.map(serde_json::Value::Object),
        Some(json!({
            "codexRouter": auto,
            "claudeCode": {"options": {"plugins": [{"type": "local", "path": second}]}}
        })),
    );
    assert_eq!(
        unbound_session.map(serde_json::Value::Object),
        Some(json!({"codexRouter": auto})),
    );
}

#[test]
fn native_auto_receives_directories_without_router_hooks() {
    // Arrange
    let behavior = ClaudeAcpBehavior::new(ClaudeSkillSource::Unavailable(
        SkillSourceError::UnestablishedClassification,
    ));
    let work_roots = acp_client_runtime::SessionWorkRoots {
        roots: vec![
            std::path::PathBuf::from("/scratch/s"),
            std::path::PathBuf::from("/tmp/agents"),
        ],
        router_auto: true,
    };
    let auto_without_hook = acp_client_runtime::SessionWorkRoots {
        router_auto: true,
        ..acp_client_runtime::SessionWorkRoots::default()
    };

    // Act
    let meta = behavior.session_new_meta(&work_roots, &[]);
    let none = behavior.session_new_meta(&acp_client_runtime::SessionWorkRoots::default(), &[]);
    let marked = behavior.session_new_meta(&auto_without_hook, &[]);

    // Assert
    let settings = &meta.expect("Claude session settings")["codexRouter"]["workRootSettings"];
    assert_eq!(
        settings["permissions"]["additionalDirectories"],
        serde_json::json!(["/scratch/s", "/tmp/agents"])
    );
    assert!(settings.get("hooks").is_none());
    assert!(none.is_none(), "a named-mode start carries nothing");
    assert_eq!(
        marked.map(serde_json::Value::Object),
        Some(
            json!({"codexRouter": {"startMode": "auto", "workRootSettings": {"permissions": {"additionalDirectories": []}}}})
        ),
    );
}

/// The updates as claude-agent-acp 0.81.0 sends them.
#[test]
fn only_a_piece_of_an_answer_a_tool_call_and_a_marked_result_speak_of_an_own_turn() {
    use acp_client_runtime::OwnTurnSignal::{Ended, Works};
    let claude = ClaudeAcpBehavior::new(ClaudeSkillSource::Annotated);
    let text = json!({"type": "text", "text": "FERTIG"});
    let usage =
        |meta: Value| json!({"sessionUpdate": "usage_update", "used": 1, "size": 2, "_meta": meta});
    let updates = [
        (
            json!({"sessionUpdate": "agent_message_chunk", "content": text}),
            Some(Works),
        ),
        (
            json!({"sessionUpdate": "agent_thought_chunk", "content": text}),
            Some(Works),
        ),
        (
            json!({"sessionUpdate": "tool_call", "toolCallId": "t", "title": "Read"}),
            Some(Works),
        ),
        (
            usage(json!({"_claude/origin": {"kind": "task-notification"}})),
            Some(Ended),
        ),
        (
            usage(json!({"_claude/origin": {"kind": "peer"}})),
            Some(Ended),
        ),
        (usage(json!({"_claude/origin": null})), None),
        (usage(json!({"claudeCode": {}})), None),
        (
            json!({"sessionUpdate": "usage_update", "used": 1, "size": 2}),
            None,
        ),
        (
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t", "status": "completed"}),
            None,
        ),
        (
            json!({"sessionUpdate": "user_message_chunk", "content": text}),
            None,
        ),
        (json!({"sessionUpdate": "plan", "entries": []}), None),
        (
            json!({"sessionUpdate": "session_info_update", "title": "T"}),
            None,
        ),
        (
            json!({"sessionUpdate": "available_commands_update", "availableCommands": []}),
            None,
        ),
        (
            json!({"sessionUpdate": "current_mode_update", "currentModeId": "plan"}),
            None,
        ),
        (json!({}), None),
    ];
    for (update, expected) in updates {
        assert_eq!(claude.own_turn_signal(&update), expected, "{update}");
        // No other program marks the end of such work, so none of them opens a turn.
        let other = crate::CursorAcpBehavior.own_turn_signal(&update);
        assert_eq!(other, None, "{update}");
    }
}

#[test]
fn an_ask_nobody_answered_is_carried_as_this_program_can_hear_it() {
    use acp_client_runtime::{NoAnswerCarrier, UnansweredAskKind};
    let behavior = ClaudeAcpBehavior::new(ClaudeSkillSource::Unavailable(
        SkillSourceError::UnestablishedClassification,
    ));
    assert_eq!(
        [UnansweredAskKind::Permission, UnansweredAskKind::Question]
            .map(|ask| behavior.no_answer_carrier(ask)),
        [
            NoAnswerCarrier::ErrorCarriesReason,
            NoAnswerCarrier::CancelledThenMessage
        ],
    );
}

/// The person's settings can change while the Router runs, so each start asks again.
#[test]
fn a_session_beside_the_persons_own_servers_is_started_without_those() {
    let there = std::sync::Arc::new(std::sync::Mutex::new(vec![
        "agent-router-session".to_owned(),
    ]));
    let servers = there.clone();
    let behavior = ClaudeAcpBehavior::new(ClaudeSkillSource::Annotated)
        .beside(move || servers.lock().unwrap().clone());
    let roots = |router_auto| acp_client_runtime::SessionWorkRoots {
        roots: Vec::new(),
        router_auto,
    };
    let meta = behavior.session_new_meta(&roots(false), &[]).unwrap();
    assert_eq!(
        Value::Object(meta),
        json!({"codexRouter": {"deniedServers": ["agent-router-session"]}})
    );
    let meta = behavior.session_new_meta(&roots(true), &[]).unwrap();
    assert_eq!(meta["codexRouter"]["startMode"], "auto");
    assert_eq!(
        meta["codexRouter"]["deniedServers"],
        json!(["agent-router-session"])
    );
    there.lock().unwrap().clear();
    assert_eq!(behavior.session_new_meta(&roots(false), &[]), None);
}
