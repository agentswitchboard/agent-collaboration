#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use fleet_rpc::CorrelatedRpc;

#[path = "keep_warm_rpc_amendment_test.rs"]
mod amendment;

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

fn check(request: &KeepWarmCallRequest, answer: KeepWarmAnswer) -> bool {
    KeepWarmCommandRpc::check_reply(
        KeepWarmCommandRpc::reply_context(request),
        KeepWarmCommandReply {
            result: KeepWarmResult::Answered { answer },
        },
    )
    .is_ok()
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
            model: None,
            policy,
        },
    };
    let row = |policy| KeepWarmOverrideView {
        override_id: sample_override_id("0101"),
        scope: scope.clone(),
        harness: HarnessKind::Claude,
        model: None,
        policy,
        created_at: sample_time(),
        updated_at: sample_time(),
    };
    assert!(check(
        &request,
        KeepWarmAnswer::Set {
            override_row: row(policy)
        }
    ));
    // Different policy in reply must be rejected!
    assert!(!check(
        &request,
        KeepWarmAnswer::Set {
            override_row: row(KeepWarmPolicyWire::Disabled {})
        }
    ));
}

fn listed_row(
    suffix: &str,
    scope: KeepWarmScopeWire,
    harness: HarnessKind,
) -> KeepWarmOverrideView {
    KeepWarmOverrideView {
        override_id: sample_override_id(suffix),
        scope,
        harness,
        model: None,
        policy: KeepWarmPolicyWire::Enabled {
            every_minutes: 20,
            for_hours: 2,
        },
        created_at: sample_time(),
        updated_at: sample_time(),
    }
}

#[test]
fn list_reply_rejects_duplicate_or_unsorted_rows_and_bad_cursors() {
    let row_a = listed_row(
        "0201",
        KeepWarmScopeWire::Machine {
            id: sample_machine(),
        },
        HarnessKind::Cursor,
    );
    let row_b = listed_row(
        "0202",
        KeepWarmScopeWire::Org { id: sample_org() },
        HarnessKind::Claude,
    );
    let list = |after| KeepWarmCallRequest::Session {
        session_id: sample_session(),
        secret: sample_secret(),
        operation: KeepWarmOperation::List {
            after,
            limit: Some(2),
        },
    };
    let req = list(None);

    // Valid strictly ascending page with matching cursor passes.
    assert!(check(
        &req,
        KeepWarmAnswer::Listed {
            overrides: vec![row_a.clone(), row_b.clone()],
            next: Some(row_b.key()),
        }
    ));
    // Duplicate row rejected.
    assert!(!check(
        &req,
        KeepWarmAnswer::Listed {
            overrides: vec![row_a.clone(), row_a.clone()],
            next: None,
        }
    ));
    // Non-advancing cursor (row <= after) rejected.
    assert!(!check(
        &list(Some(row_b.key())),
        KeepWarmAnswer::Listed {
            overrides: vec![row_b.clone()],
            next: None,
        }
    ));
    // Cursor mismatch rejected.
    assert!(!check(
        &req,
        KeepWarmAnswer::Listed {
            overrides: vec![row_a.clone(), row_b],
            next: Some(row_a.key()),
        }
    ));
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
        model: None,
    }
}

fn effective(source: KeepWarmSourceWire) -> KeepWarmAnswer {
    KeepWarmAnswer::Effective {
        effective: EffectiveKeepWarmView {
            subject: sample_subject(),
            policy: KeepWarmPolicyWire::Disabled {},
            source,
            session_toggle_enabled: true,
        },
    }
}

#[test]
fn effective_reply_rejects_unrelated_scopes_and_non_rfc4122_override_ids() {
    let req = KeepWarmCallRequest::ResolveForRegisteredSession {
        session_id: sample_session(),
        model: None,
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
        assert!(!check(
            &req,
            effective(KeepWarmSourceWire::Override {
                scope,
                override_id: sample_override_id("0301"),
                model: None,
            })
        ));
    }

    // Wrong subject session_id rejected even for CompiledDefault.
    let mut wrong_subject = sample_subject();
    wrong_subject.session_id = sample_other_session();
    assert!(!check(
        &req,
        KeepWarmAnswer::Effective {
            effective: EffectiveKeepWarmView {
                subject: wrong_subject,
                policy: KeepWarmPolicyWire::Disabled {},
                source: KeepWarmSourceWire::CompiledDefault {},
                session_toggle_enabled: true,
            },
        }
    ));

    // Non-RFC4122 variant UUIDv7 (variant nibble `c` instead of `8..b`) rejected.
    assert!(!check(
        &req,
        effective(KeepWarmSourceWire::Override {
            scope: KeepWarmScopeWire::Org { id: sample_org() },
            override_id: "019f0000-0000-7000-c000-000000000301".to_owned(),
            model: None,
        })
    ));

    // Matching Org override with valid RFC4122 UUIDv7 accepted.
    assert!(check(
        &req,
        effective(KeepWarmSourceWire::Override {
            scope: KeepWarmScopeWire::Org { id: sample_org() },
            override_id: sample_override_id("0301"),
            model: None,
        })
    ));
}
