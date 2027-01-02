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
        max_pings: 4,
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
            max_pings: 2,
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

fn v6_answer(answer: KeepWarmAnswer) -> KeepWarmAnswer {
    use crate::{
        CentralCallReply, DataFrame, EgressReader, LinkFrame, MacVocabulary, TypedCallResult,
    };
    let frame = LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id: sample_override_id("0234").parse().unwrap(),
        result: Box::new(TypedCallResult::Answered {
            reply: CentralCallReply::KeepWarmCommand(fleet_rpc::Envelope {
                target: sample_org(),
                body: KeepWarmCommandReply {
                    result: KeepWarmResult::Answered { answer },
                },
            }),
        }),
    });
    let adapted =
        crate::mac_vocabulary::adapt_for_reader(&frame, EgressReader::Mac(MacVocabulary::V6))
            .unwrap();
    let LinkFrame::Data(DataFrame::CentralCallReply { result, .. }) = adapted.into_owned() else {
        panic!("missing reply")
    };
    let TypedCallResult::Answered {
        reply: CentralCallReply::KeepWarmCommand(envelope),
    } = *result
    else {
        panic!("missing envelope")
    };
    let KeepWarmResult::Answered { answer } = envelope.body.result else {
        panic!("unexpected refusal")
    };
    answer
}

#[test]
fn legacy_set_keeps_the_exact_requested_hours() {
    for (minutes, hours) in [
        (20, 1),
        (30, 1),
        (60, 1),
        (120, 1),
        (45, 3),
        (55, 3),
        (23, 1),
    ] {
        let scope = KeepWarmScopeWire::Org { id: sample_org() };
        let json = serde_json::json!({"operation":"set","scope":scope,"harness":"claude","policy":{"kind":"enabled","everyMinutes":minutes,"forHours":hours}});
        let operation: KeepWarmOperation = serde_json::from_value(json.clone()).unwrap();
        let KeepWarmOperation::Set { policy, .. } = operation else {
            panic!("expected Set")
        };
        let req = KeepWarmCallRequest::Session {
            session_id: sample_session(),
            secret: sample_secret(),
            operation,
        };
        let mut row = listed_row("0421", scope, HarnessKind::Claude);
        row.policy = policy;
        let answer = v6_answer(KeepWarmAnswer::Set { override_row: row });
        assert!(check(&req, answer.clone()));
        let KeepWarmAnswer::Set { override_row } = answer else {
            panic!("expected Set")
        };
        assert_eq!(
            serde_json::to_value(override_row.policy).unwrap(),
            json["policy"]
        );
    }
}

#[test]
fn frozen_v6_payloads_normalize_and_ambiguous_budgets_fail() {
    let policy: KeepWarmPolicyWire =
        serde_json::from_str(r#"{"kind":"enabled","everyMinutes":20,"forHours":1}"#).unwrap();
    assert_eq!(
        policy,
        KeepWarmPolicyWire::Enabled {
            every_minutes: 20,
            max_pings: 2
        }
    );
    let source: KeepWarmSourceWire = serde_json::from_str(
        r#"{"kind":"sessionToggleOff","inheritedEveryMinutes":23,"inheritedForHours":1}"#,
    )
    .unwrap();
    assert_eq!(
        source,
        KeepWarmSourceWire::SessionToggleOff {
            inherited_every_minutes: 23,
            inherited_max_pings: 2
        }
    );
    for extra in [
        "",
        r#","forHours":0"#,
        r#","forHours":169"#,
        r#","forHours":1,"maxPings":3"#,
        r#","forHours":null,"maxPings":3"#,
    ] {
        assert!(
            serde_json::from_str::<KeepWarmPolicyWire>(&format!(
                r#"{{"kind":"enabled","everyMinutes":20{extra}}}"#
            ))
            .is_err()
        );
    }
}

#[test]
fn v6_reads_receive_only_legacy_budget_fields() {
    let mut row = listed_row(
        "0422",
        KeepWarmScopeWire::Org { id: sample_org() },
        HarnessKind::Claude,
    );
    row.policy = KeepWarmPolicyWire::Enabled {
        every_minutes: 60,
        max_pings: 1,
    };
    let active = EffectiveKeepWarmView {
        subject: sample_subject(),
        policy: row.policy,
        source: KeepWarmSourceWire::CompiledDefault {},
        session_toggle_enabled: true,
    };
    let paused = EffectiveKeepWarmView {
        subject: sample_subject(),
        policy: KeepWarmPolicyWire::Disabled {},
        source: KeepWarmSourceWire::SessionToggleOff {
            inherited_every_minutes: 60,
            inherited_max_pings: 1,
        },
        session_toggle_enabled: false,
    };
    for answer in [
        KeepWarmAnswer::Listed {
            overrides: vec![row],
            next: None,
        },
        KeepWarmAnswer::Effective { effective: active },
        KeepWarmAnswer::SessionToggle {
            enabled: false,
            session_id: sample_session(),
            effective: paused,
        },
    ] {
        let encoded = serde_json::to_string(&v6_answer(answer)).unwrap();
        assert!(!encoded.contains("Pings"));
        assert!(
            encoded.contains(r#""forHours":2"#) || encoded.contains(r#""inheritedForHours":2"#),
            "{encoded}"
        );
    }
}
