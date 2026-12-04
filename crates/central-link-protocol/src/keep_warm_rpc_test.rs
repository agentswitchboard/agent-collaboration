#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use fleet_rpc::CorrelatedRpc;
use serde_json::json;

fn org_id() -> OrganizationId {
    OrganizationId::try_from("019f0000-0000-7000-8000-000000000001".to_owned()).unwrap()
}

fn machine_id() -> MachineId {
    "019f0000-0000-7000-8000-000000000002".parse().unwrap()
}

fn timestamp() -> Timestamp {
    "2030-01-01T12:00:00Z".parse().unwrap()
}

#[test]
fn set_reply_correlation_accepts_matching_target_and_rejects_mismatched_or_invalid_cadence() {
    let request = KeepWarmOperation::Set {
        scope: KeepWarmScopeWire::Org { id: org_id() },
        harness: HarnessKind::Claude,
        policy: KeepWarmPolicyWire::Enabled {
            every_minutes: 30,
            for_hours: 4,
        },
    };
    let expected = KeepWarmCommandRpc::reply_context(&request);
    let matching = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Set {
                override_row: KeepWarmOverrideView {
                    override_id: "019f0000-0000-7000-8000-000000000099".to_owned(),
                    scope: KeepWarmScopeWire::Org { id: org_id() },
                    harness: HarnessKind::Claude,
                    policy: KeepWarmPolicyWire::Enabled {
                        every_minutes: 30,
                        for_hours: 4,
                    },
                    created_at: timestamp(),
                    updated_at: timestamp(),
                },
            },
        },
    };
    assert_eq!(
        KeepWarmCommandRpc::check_reply(expected.clone(), matching.clone())
            .unwrap()
            .into_wire(),
        matching
    );

    let wrong_scope = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Set {
                override_row: KeepWarmOverrideView {
                    override_id: "019f0000-0000-7000-8000-000000000099".to_owned(),
                    scope: KeepWarmScopeWire::Machine { id: machine_id() },
                    harness: HarnessKind::Claude,
                    policy: KeepWarmPolicyWire::Disabled {},
                    created_at: timestamp(),
                    updated_at: timestamp(),
                },
            },
        },
    };
    assert_eq!(
        KeepWarmCommandRpc::check_reply(expected.clone(), wrong_scope),
        Err(KeepWarmReplyMismatch::MismatchedOverrideTarget)
    );

    let bad_cadence = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Set {
                override_row: KeepWarmOverrideView {
                    override_id: "019f0000-0000-7000-8000-000000000099".to_owned(),
                    scope: KeepWarmScopeWire::Org { id: org_id() },
                    harness: HarnessKind::Claude,
                    policy: KeepWarmPolicyWire::Enabled {
                        every_minutes: 0,
                        for_hours: 4,
                    },
                    created_at: timestamp(),
                    updated_at: timestamp(),
                },
            },
        },
    };
    assert_eq!(
        KeepWarmCommandRpc::check_reply(expected.clone(), bad_cadence),
        Err(KeepWarmReplyMismatch::InvalidCadence)
    );

    let wrong_kind = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Cleared { cleared: true },
        },
    };
    assert_eq!(
        KeepWarmCommandRpc::check_reply(expected, wrong_kind),
        Err(KeepWarmReplyMismatch::WrongAnswerKind)
    );
}

#[test]
fn list_reply_correlation_enforces_requested_page_limit() {
    let request = KeepWarmOperation::List {
        after: None,
        limit: Some(1),
    };
    let expected = KeepWarmCommandRpc::reply_context(&request);
    let row = KeepWarmOverrideView {
        override_id: "019f0000-0000-7000-8000-000000000099".to_owned(),
        scope: KeepWarmScopeWire::Org { id: org_id() },
        harness: HarnessKind::Claude,
        policy: KeepWarmPolicyWire::Disabled {},
        created_at: timestamp(),
        updated_at: timestamp(),
    };
    let oversized = KeepWarmCommandReply {
        result: KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Listed {
                overrides: vec![row.clone(), row],
                next: None,
            },
        },
    };
    assert_eq!(
        KeepWarmCommandRpc::check_reply(expected, oversized),
        Err(KeepWarmReplyMismatch::PageTooLarge)
    );
}

#[test]
fn wire_types_round_trip_json_and_reject_unknown_fields() {
    let op = KeepWarmOperation::Set {
        scope: KeepWarmScopeWire::Machine { id: machine_id() },
        harness: HarnessKind::Cursor,
        policy: KeepWarmPolicyWire::Enabled {
            every_minutes: 25,
            for_hours: 6,
        },
    };
    let encoded = serde_json::to_string(&op).unwrap();
    let decoded: KeepWarmOperation = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, op);

    let extra_field = json!({
        "operation": "clear",
        "scope": { "kind": "machine", "id": machine_id().to_string() },
        "harness": "claude",
        "extra": true
    });
    assert!(serde_json::from_value::<KeepWarmOperation>(extra_field).is_err());
}
