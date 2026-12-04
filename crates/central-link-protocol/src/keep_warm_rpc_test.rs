#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use fleet_rpc::CorrelatedRpc;

fn sample_org() -> OrganizationId {
    OrganizationId::try_from("019f0000-0000-7000-8000-000000000001".to_owned()).expect("org")
}

fn sample_machine() -> MachineId {
    "019f0000-0000-7000-8000-000000000002"
        .parse()
        .expect("machine")
}

fn sample_session() -> CentralSessionId {
    "019f0000-0000-7000-8000-000000000003"
        .parse()
        .expect("session")
}

fn sample_other_session() -> CentralSessionId {
    "019f0000-0000-7000-8000-000000000004"
        .parse()
        .expect("other session")
}

fn sample_override_id(suffix: &str) -> String {
    format!("019f0000-0000-7000-8000-00000000{suffix}")
}

fn sample_secret() -> SessionSecret {
    SessionSecret::from_bytes(&[0x3c; 32])
}

fn sample_time() -> Timestamp {
    "2026-12-03T12:00:00Z".parse().expect("timestamp")
}

#[test]
fn debug_redacts_session_secret() {
    let request = KeepWarmCallRequest::Session {
        session_id: sample_session(),
        secret: sample_secret(),
        operation: KeepWarmOperation::List {
            after: None,
            limit: Some(10),
        },
    };
    let rendered = format!("{request:?}");
    assert!(rendered.contains("KeepWarmCallRequest::Session"));
    assert!(!rendered.contains("3c3c"));
}

#[test]
fn set_reply_requires_exact_scope_harness_policy_and_uuidv7_id() {
    let scope = KeepWarmScopeWire::Org { id: sample_org() };
    let policy = KeepWarmPolicyWire::Enabled {
        every_minutes: 30,
        for_hours: 4,
    };
    let request = KeepWarmCallRequest::Session {
        session_id: sample_session(),
        secret: sample_secret(),
        operation: KeepWarmOperation::Set {
            scope: scope.clone(),
            harness: HarnessKind::Claude,
            policy,
        },
    };
    let ok_reply = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Set {
                override_row: KeepWarmOverrideView {
                    override_id: sample_override_id("0101"),
                    scope: scope.clone(),
                    harness: HarnessKind::Claude,
                    policy,
                    created_at: sample_time(),
                    updated_at: sample_time(),
                },
            },
        },
    };
    assert!(
        KeepWarmCommandRpc::check_reply(KeepWarmCommandRpc::reply_context(&request), ok_reply)
            .is_ok()
    );

    // Different policy in reply must be rejected!
    let wrong_policy = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Set {
                override_row: KeepWarmOverrideView {
                    override_id: sample_override_id("0101"),
                    scope,
                    harness: HarnessKind::Claude,
                    policy: KeepWarmPolicyWire::Disabled {},
                    created_at: sample_time(),
                    updated_at: sample_time(),
                },
            },
        },
    };
    assert_eq!(
        KeepWarmCommandRpc::check_reply(KeepWarmCommandRpc::reply_context(&request), wrong_policy),
        Err(KeepWarmReplyMismatch)
    );
}

#[test]
fn list_reply_rejects_duplicate_or_unsorted_rows_and_bad_cursors() {
    let row_a = KeepWarmOverrideView {
        override_id: sample_override_id("0201"),
        scope: KeepWarmScopeWire::Machine {
            id: sample_machine(),
        },
        harness: HarnessKind::Cursor,
        policy: KeepWarmPolicyWire::Enabled {
            every_minutes: 20,
            for_hours: 2,
        },
        created_at: sample_time(),
        updated_at: sample_time(),
    };
    let row_b = KeepWarmOverrideView {
        override_id: sample_override_id("0202"),
        scope: KeepWarmScopeWire::Org { id: sample_org() },
        harness: HarnessKind::Claude,
        policy: KeepWarmPolicyWire::Enabled {
            every_minutes: 45,
            for_hours: 6,
        },
        created_at: sample_time(),
        updated_at: sample_time(),
    };
    let req = KeepWarmCallRequest::Session {
        session_id: sample_session(),
        secret: sample_secret(),
        operation: KeepWarmOperation::List {
            after: None,
            limit: Some(2),
        },
    };

    // Valid strictly ascending page with matching cursor passes.
    let valid = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Listed {
                overrides: vec![row_a.clone(), row_b.clone()],
                next: Some(row_b.key()),
            },
        },
    };
    assert!(
        KeepWarmCommandRpc::check_reply(KeepWarmCommandRpc::reply_context(&req), valid).is_ok()
    );

    // Duplicate row rejected.
    let duplicate = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Listed {
                overrides: vec![row_a.clone(), row_a.clone()],
                next: None,
            },
        },
    };
    assert_eq!(
        KeepWarmCommandRpc::check_reply(KeepWarmCommandRpc::reply_context(&req), duplicate),
        Err(KeepWarmReplyMismatch)
    );

    // Non-advancing cursor (row <= after) rejected.
    let after_req = KeepWarmCallRequest::Session {
        session_id: sample_session(),
        secret: sample_secret(),
        operation: KeepWarmOperation::List {
            after: Some(row_b.key()),
            limit: Some(2),
        },
    };
    let stale_row = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Listed {
                overrides: vec![row_b.clone()],
                next: None,
            },
        },
    };
    assert_eq!(
        KeepWarmCommandRpc::check_reply(KeepWarmCommandRpc::reply_context(&after_req), stale_row),
        Err(KeepWarmReplyMismatch)
    );

    // Cursor mismatch rejected.
    let bad_cursor = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Listed {
                overrides: vec![row_a.clone(), row_b],
                next: Some(row_a.key()),
            },
        },
    };
    assert_eq!(
        KeepWarmCommandRpc::check_reply(KeepWarmCommandRpc::reply_context(&req), bad_cursor),
        Err(KeepWarmReplyMismatch)
    );
}

fn sample_workspace() -> WorkspaceId {
    "019f0000-0000-7000-8000-000000000005"
        .parse()
        .expect("workspace")
}

fn sample_other_org() -> OrganizationId {
    OrganizationId::try_from("019f0000-0000-7000-8000-000000000011".to_owned()).expect("other org")
}

fn sample_other_workspace() -> WorkspaceId {
    "019f0000-0000-7000-8000-000000000015"
        .parse()
        .expect("other workspace")
}

fn sample_other_machine() -> MachineId {
    "019f0000-0000-7000-8000-000000000012"
        .parse()
        .expect("other machine")
}

fn sample_subject() -> KeepWarmSubjectView {
    KeepWarmSubjectView {
        organization_id: sample_org(),
        workspace_id: sample_workspace(),
        machine_id: sample_machine(),
        session_id: sample_session(),
        harness: HarnessKind::Claude,
    }
}

#[test]
fn effective_reply_rejects_unrelated_scopes_and_non_rfc4122_override_ids() {
    let req = KeepWarmCallRequest::ResolveForRegisteredSession {
        session_id: sample_session(),
    };
    let bad_sources = [
        KeepWarmScopeWire::Session {
            id: sample_other_session(),
        },
        KeepWarmScopeWire::Machine {
            id: sample_other_machine(),
        },
        KeepWarmScopeWire::Workspace {
            id: sample_other_workspace(),
        },
        KeepWarmScopeWire::Org {
            id: sample_other_org(),
        },
    ];
    for scope in bad_sources {
        let wrong = KeepWarmCommandReply {
            result: KeepWarmResult::Answered {
                answer: KeepWarmAnswer::Effective {
                    effective: EffectiveKeepWarmView {
                        subject: sample_subject(),
                        policy: KeepWarmPolicyWire::Disabled {},
                        source: KeepWarmSourceWire::Override {
                            scope,
                            override_id: sample_override_id("0301"),
                        },
                    },
                },
            },
        };
        assert_eq!(
            KeepWarmCommandRpc::check_reply(KeepWarmCommandRpc::reply_context(&req), wrong),
            Err(KeepWarmReplyMismatch)
        );
    }

    // Wrong subject session_id rejected even for CompiledDefault.
    let mut wrong_subject = sample_subject();
    wrong_subject.session_id = sample_other_session();
    let wrong_subject_reply = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Effective {
                effective: EffectiveKeepWarmView {
                    subject: wrong_subject,
                    policy: KeepWarmPolicyWire::Disabled {},
                    source: KeepWarmSourceWire::CompiledDefault {},
                },
            },
        },
    };
    assert_eq!(
        KeepWarmCommandRpc::check_reply(
            KeepWarmCommandRpc::reply_context(&req),
            wrong_subject_reply
        ),
        Err(KeepWarmReplyMismatch)
    );

    // Non-RFC4122 variant UUIDv7 (variant nibble `c` instead of `8..b`) rejected.
    let bad_variant = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Effective {
                effective: EffectiveKeepWarmView {
                    subject: sample_subject(),
                    policy: KeepWarmPolicyWire::Disabled {},
                    source: KeepWarmSourceWire::Override {
                        scope: KeepWarmScopeWire::Org { id: sample_org() },
                        override_id: "019f0000-0000-7000-c000-000000000301".to_owned(),
                    },
                },
            },
        },
    };
    assert_eq!(
        KeepWarmCommandRpc::check_reply(KeepWarmCommandRpc::reply_context(&req), bad_variant),
        Err(KeepWarmReplyMismatch)
    );

    // Matching Org override with valid RFC4122 UUIDv7 accepted.
    let ok = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Effective {
                effective: EffectiveKeepWarmView {
                    subject: sample_subject(),
                    policy: KeepWarmPolicyWire::Disabled {},
                    source: KeepWarmSourceWire::Override {
                        scope: KeepWarmScopeWire::Org { id: sample_org() },
                        override_id: sample_override_id("0301"),
                    },
                },
            },
        },
    };
    assert!(KeepWarmCommandRpc::check_reply(KeepWarmCommandRpc::reply_context(&req), ok).is_ok());
}
