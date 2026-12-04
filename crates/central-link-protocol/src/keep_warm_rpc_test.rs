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

#[test]
fn effective_reply_rejects_unrelated_session_override_source() {
    let req = KeepWarmCallRequest::ResolveForRegisteredSession {
        session_id: sample_session(),
    };
    let wrong_session_source = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Effective {
                effective: EffectiveKeepWarmView {
                    policy: KeepWarmPolicyWire::Disabled {},
                    source: KeepWarmSourceWire::Override {
                        scope: KeepWarmScopeWire::Session {
                            id: sample_other_session(),
                        },
                        override_id: sample_override_id("0301"),
                    },
                },
            },
        },
    };
    assert_eq!(
        KeepWarmCommandRpc::check_reply(
            KeepWarmCommandRpc::reply_context(&req),
            wrong_session_source
        ),
        Err(KeepWarmReplyMismatch)
    );
}
