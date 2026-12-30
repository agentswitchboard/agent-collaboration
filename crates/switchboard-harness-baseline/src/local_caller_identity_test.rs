use super::*;
use serde_json::json;

fn signature(team: &str, id: &str) -> ObservedProcessSignature {
    ObservedProcessSignature {
        category: ObservedSignatureCategory::DeveloperId,
        status_flags: 0x22010311,
        team_id: Some(team.into()),
        identifier: Some(id.into()),
        cdhash_hex: None,
        entitlement_keys: vec![],
        has_non_empty_der_entitlements: false,
    }
}

#[test]
fn developer_id_needs_the_maker_program_and_expected_rights() {
    use KnownInteractiveProgram as Program;
    for (team, id, program) in [
        ("Q6L2SF6YDW", "com.anthropic.claude-code", Program::Claude),
        ("2DC432GLL2", "codex", Program::Codex),
        ("EQHXZ8M8AV", "cli", Program::Antigravity),
    ] {
        let mut sig = signature(team, id);
        assert_eq!(
            classify_program_signature(&sig),
            ProgramClassification::Verified { program }
        );
        for flags in [1, 0x10000, 0x10003, 0x10005, 0x10021, 0x30001, 0x10010001] {
            sig.status_flags = flags;
            assert!(matches!(
                classify_program_signature(&sig),
                ProgramClassification::ForbiddenRights { .. }
            ));
        }
        sig.status_flags = 0x10001;
        for key in [
            "com.apple.security.get-task-allow",
            "com.apple.security.cs.allow-dyld-environment-variables",
            "com.apple.security.cs.debugger",
            "<unparseable-xml-entitlements>",
            "com.apple.security.cs.disable-library-validation",
        ] {
            sig.entitlement_keys = vec![key.into()];
            assert_eq!(
                matches!(
                    classify_program_signature(&sig),
                    ProgramClassification::Verified { .. }
                ),
                program == Program::Claude && key.ends_with("disable-library-validation")
            );
        }
    }
    for (team, id, expected) in [
        ("HX7739G8FX", "node", Program::CursorNode),
        (
            "VDXQ22DGB9",
            "com.todesktop.230313mzl4w4u92",
            Program::CursorApp,
        ),
    ] {
        let mut sig = signature(team, id);
        sig.status_flags |= 4;
        assert!(
            matches!(classify_program_signature(&sig),ProgramClassification::WeakSignaturePerRun{program,..} if program==expected)
        );
    }
    for sig in [
        signature("unknown", "codex"),
        signature("2DC432GLL2", "other"),
        ObservedProcessSignature {
            category: ObservedSignatureCategory::Platform,
            ..signature("2DC432GLL2", "codex")
        },
    ] {
        assert!(matches!(
            classify_program_signature(&sig),
            ProgramClassification::Unrecognized { .. }
        ));
    }
}

#[test]
fn caller_is_not_its_own_ancestor_and_shared_router_is_not_an_agent() {
    let caller = RunningProgram {
        process: 42,
        name: "codex",
        file: None,
        is_of_this_user: true,
    };
    let router = RunningProgram {
        process: 4,
        name: "codex-router",
        ..caller
    };
    assert_eq!(nested_agent_ancestor(&[caller, router]), None);
    for name in ["claude", "agy", "codex", "cursor-agent"] {
        let parent = RunningProgram {
            process: 20,
            name,
            ..caller
        };
        assert_eq!(
            nested_agent_ancestor(&[caller, router, parent])
                .unwrap()
                .process,
            20
        );
        assert_eq!(
            nested_agent_ancestor(&[
                caller,
                RunningProgram {
                    is_of_this_user: false,
                    ..parent
                }
            ]),
            None
        );
    }
}

#[test]
fn versioned_agent_installations_identify_the_ancestor_by_path() {
    let caller = RunningProgram {
        process: 91,
        name: "shell",
        file: None,
        is_of_this_user: true,
    };
    for (name, file, expected) in [
        (
            "2.1.356",
            "/home/user/.local/share/claude/versions/2.1.356",
            Some("claude"),
        ),
        (
            "node",
            "/home/user/.local/share/cursor-agent/versions/2026.12.15/node",
            Some("cursor-agent"),
        ),
        (
            "node",
            "/home/user/.local/share/other/versions/2026.12.15/node",
            None,
        ),
        (
            "2.1.356",
            "/home/user/.local/share/other/versions/2.1.356",
            None,
        ),
    ] {
        let parent = RunningProgram {
            process: 90,
            name,
            file: Some(std::path::Path::new(file)),
            ..caller
        };
        assert_eq!(
            nested_agent_ancestor(&[caller, parent]),
            expected.map(|program| NestedAgentAncestor {
                program: program.to_owned(),
                process: 90
            }),
            "{file}"
        );
    }
}

#[test]
fn chat_identity_uses_the_programs_own_fields() {
    let mut meta = json!({"sessionId":"wrong","threadId":"thread","antigravity.google/conversation_id":"child","antigravity.google/root_conversation_id":"root"});
    let map = meta.as_object_mut().unwrap();
    assert_eq!(extract_codex_chat_id(map).as_deref(), Some("thread"));
    assert_eq!(
        extract_antigravity_chat_ids(map).effective_chat_id(),
        Some("root")
    );
    map.remove("antigravity.google/root_conversation_id");
    map.remove("threadId");
    assert_eq!(extract_codex_chat_id(map), None);
    assert_eq!(
        extract_antigravity_chat_ids(map).effective_chat_id(),
        Some("child")
    );
    for invalid in ["", "a\0b", &"a".repeat(4097)] {
        assert_eq!(validate_observed_chat_id(invalid), None)
    }
    assert!(validate_observed_chat_id(&"é".repeat(2048)).is_some());
    for claim in [
        ClaudeRunSessionClaim::StaleStartTime {
            recorded_seconds: 2,
            expected_seconds: 1,
        },
        ClaudeRunSessionClaim::MissingProcStart {
            session_id: Some("chat".into()),
        },
        ClaudeRunSessionClaim::NotFound,
        ClaudeRunSessionClaim::Unreadable,
        ClaudeRunSessionClaim::PidMismatch,
    ] {
        assert!(claim.matched_chat().is_none());
    }
    assert_eq!(
        ClaudeRunSessionClaim::Matched {
            session_id: "chat".into(),
            conflicting_live_pids: vec![12]
        }
        .matched_chat(),
        Some("chat")
    );
}

#[test]
fn refusals_have_precedence_and_disagreement_compares_the_admitted_identity() {
    use ShadowRefusalReason as Why;
    let class = ProgramClassification::Verified {
        program: KnownInteractiveProgram::Codex,
    };
    let mut facts = ShadowEvidence {
        classification: Ok(&class),
        nested: None,
        chat_id: Some("chat"),
        missing_reason: "absent",
        conflicts: &[],
        admitted: Some("chat"),
        claimed: None,
    };
    let allow = evaluate_shadow_verdict(&facts);
    assert!(matches!(allow, ShadowVerdict::WouldAllow { .. }));
    facts.claimed = Some("wrong");
    let refuse = evaluate_shadow_verdict(&facts);
    assert!(matches!(
        refuse,
        ShadowVerdict::WouldRefuse(Why::ClaimedSessionMismatch { .. })
    ));
    facts.admitted = None;
    assert!(matches!(
        evaluate_shadow_verdict(&facts),
        ShadowVerdict::WouldRefuse(Why::ChatNotAdmitted { .. })
    ));
    facts.conflicts = &[21];
    assert!(matches!(
        evaluate_shadow_verdict(&facts),
        ShadowVerdict::WouldRefuse(Why::ConflictingChatRuns { .. })
    ));
    facts.chat_id = None;
    assert!(matches!(
        evaluate_shadow_verdict(&facts),
        ShadowVerdict::WouldRefuse(Why::MissingChatIdentity { .. })
    ));
    let weak = classify_program_signature(&signature("HX7739G8FX", "node"));
    facts.classification = Ok(&weak);
    let approval = evaluate_shadow_verdict(&facts);
    assert!(matches!(
        approval,
        ShadowVerdict::WouldRequirePerRunApproval { .. }
    ));
    facts.nested = Some(NestedAgentAncestor {
        process: 4,
        program: "agy".into(),
    });
    assert!(matches!(
        evaluate_shadow_verdict(&facts),
        ShadowVerdict::WouldRefuse(Why::NestedBelowAgentChat { .. })
    ));
    facts.classification = Err(Why::SignatureUnavailable {
        detail: "gone".into(),
    });
    assert!(matches!(
        evaluate_shadow_verdict(&facts),
        ShadowVerdict::WouldRefuse(Why::SignatureUnavailable { .. })
    ));
    for (old, expected) in [
        (
            OldCallerAnswer::BelievedAdmittedChat {
                session_id: "chat".into(),
            },
            [false, true, true],
        ),
        (
            OldCallerAnswer::BelievedAdmittedChat {
                session_id: "other".into(),
            },
            [true, true, true],
        ),
        (OldCallerAnswer::UnprovenToolAllowed, [false, true, true]),
        (OldCallerAnswer::UnprovenDecidedByTool, [true, true, true]),
        (OldCallerAnswer::UnprovenWillBeRefused, [true, false, false]),
    ] {
        assert_eq!(
            [&allow, &refuse, &approval].map(|new| disagrees_with_old_answer(&old, new)),
            expected
        );
    }
}
