//! The D99 amendment on the wire: model keys, model-specific overrides and the
//! session's own toggle, with strict reply correlation.
use super::*;
use hegel::generators as gs;

fn gpt() -> KeepWarmModelWire {
    KeepWarmModelWire::normalize("GPT-5").expect("model")
}

fn toggle_request(enabled: bool) -> KeepWarmCallRequest {
    KeepWarmCallRequest::Session {
        session_id: sample_session(),
        secret: sample_secret(),
        operation: KeepWarmOperation::SetSessionToggle {
            enabled,
            model: None,
        },
    }
}

fn toggle_answer(
    enabled: bool,
    policy: KeepWarmPolicyWire,
    source: KeepWarmSourceWire,
) -> KeepWarmAnswer {
    KeepWarmAnswer::SessionToggle {
        session_id: sample_session(),
        enabled,
        effective: EffectiveKeepWarmView {
            subject: sample_subject(),
            policy,
            source,
            session_toggle_enabled: enabled,
        },
    }
}

#[hegel::test(test_cases = 300)]
fn a_wire_model_is_accepted_exactly_in_normalized_form(case: hegel::TestCase) {
    let raw = case.draw(gs::text().max_size(140));
    let decoded = serde_json::from_value::<KeepWarmModelWire>(serde_json::json!(raw));
    match KeepWarmModelWire::normalize(&raw) {
        Ok(normal) if normal.as_str() == raw => {
            assert_eq!(decoded.expect("normalized text decodes"), normal);
        }
        Ok(_) | Err(_) => assert!(decoded.is_err(), "accepted non-normal {raw:?}"),
    }
}

#[test]
fn operations_round_trip_and_an_absent_model_is_omitted() {
    let operations = [
        KeepWarmOperation::Set {
            scope: KeepWarmScopeWire::Machine {
                id: sample_machine(),
            },
            harness: HarnessKind::Cursor,
            model: Some(gpt()),
            policy: KeepWarmPolicyWire::Enabled {
                every_minutes: 20,
                for_hours: 2,
            },
        },
        KeepWarmOperation::Clear {
            scope: KeepWarmScopeWire::Org { id: sample_org() },
            harness: HarnessKind::Antigravity,
            model: None,
        },
        KeepWarmOperation::ResolveEffective {
            session_id: sample_session(),
            model: Some(gpt()),
        },
        KeepWarmOperation::SetSessionToggle {
            enabled: false,
            model: Some(gpt()),
        },
    ];
    for operation in operations {
        let wire = serde_json::to_value(&operation).expect("serialize");
        assert_eq!(
            serde_json::from_value::<KeepWarmOperation>(wire.clone()).expect("decode"),
            operation
        );
        if let KeepWarmOperation::Clear { .. } = operation {
            assert!(wire.get("model").is_none(), "{wire}");
        }
    }
    assert_eq!(
        serde_json::to_value(KeepWarmOperation::SetSessionToggle {
            enabled: true,
            model: None
        })
        .unwrap(),
        serde_json::json!({"operation": "setSessionToggle", "enabled": true})
    );
    let shouting = serde_json::json!({
        "operation": "clear",
        "scope": {"kind": "org", "id": sample_org()},
        "harness": "cursor",
        "model": "GPT-5"
    });
    assert!(serde_json::from_value::<KeepWarmOperation>(shouting).is_err());
}

#[test]
fn set_reply_must_echo_the_requested_model() {
    let scope = KeepWarmScopeWire::Machine {
        id: sample_machine(),
    };
    let policy = KeepWarmPolicyWire::Disabled {};
    let request = KeepWarmCallRequest::Session {
        session_id: sample_session(),
        secret: sample_secret(),
        operation: KeepWarmOperation::Set {
            scope: scope.clone(),
            harness: HarnessKind::Cursor,
            model: Some(gpt()),
            policy,
        },
    };
    let row = |model| KeepWarmAnswer::Set {
        override_row: KeepWarmOverrideView {
            override_id: sample_override_id("0501"),
            scope: scope.clone(),
            harness: HarnessKind::Cursor,
            model,
            policy,
            created_at: sample_time(),
            updated_at: sample_time(),
        },
    };
    assert!(check(&request, row(Some(gpt()))));
    assert!(!check(&request, row(None)));
    assert!(!check(
        &request,
        row(Some(KeepWarmModelWire::normalize("composer-1").unwrap()))
    ));
}

#[test]
fn a_list_orders_a_harness_wide_row_before_its_models_and_refuses_a_session_model() {
    let scope = KeepWarmScopeWire::Machine {
        id: sample_machine(),
    };
    let mut wide = listed_row("0601", scope.clone(), HarnessKind::Cursor);
    let mut specific = listed_row("0602", scope, HarnessKind::Cursor);
    specific.model = Some(gpt());
    let req = KeepWarmCallRequest::Session {
        session_id: sample_session(),
        secret: sample_secret(),
        operation: KeepWarmOperation::List {
            after: None,
            limit: Some(5),
        },
    };
    let listed = |overrides| KeepWarmAnswer::Listed {
        overrides,
        next: None,
    };
    assert!(check(&req, listed(vec![wide.clone(), specific.clone()])));
    assert!(!check(&req, listed(vec![specific, wide.clone()])));
    wide.scope = KeepWarmScopeWire::Session {
        id: sample_session(),
    };
    wide.model = Some(gpt());
    assert!(!check(&req, listed(vec![wide])));
}

#[test]
fn an_effective_model_source_must_match_the_asked_model() {
    let req = KeepWarmCallRequest::ResolveForRegisteredSession {
        session_id: sample_session(),
        model: Some(gpt()),
    };
    let with = |subject_model, source_model| KeepWarmAnswer::Effective {
        effective: EffectiveKeepWarmView {
            subject: KeepWarmSubjectView {
                model: subject_model,
                ..sample_subject()
            },
            policy: KeepWarmPolicyWire::Disabled {},
            source: KeepWarmSourceWire::Override {
                scope: KeepWarmScopeWire::Machine {
                    id: sample_machine(),
                },
                override_id: sample_override_id("0701"),
                model: source_model,
            },
            session_toggle_enabled: true,
        },
    };
    assert!(check(&req, with(Some(gpt()), Some(gpt()))));
    assert!(check(&req, with(Some(gpt()), None)));
    assert!(
        !check(&req, with(None, None)),
        "subject must echo the model"
    );
    assert!(!check(
        &req,
        with(
            Some(gpt()),
            Some(KeepWarmModelWire::normalize("composer-1").unwrap())
        )
    ));
}

#[test]
fn a_toggle_reply_is_capped_and_reports_the_inherited_cadence_only_when_off() {
    let paused = KeepWarmSourceWire::SessionToggleOff {
        inherited_every_minutes: 55,
        inherited_for_hours: 4,
    };
    let warm = KeepWarmPolicyWire::Enabled {
        every_minutes: 55,
        for_hours: 4,
    };
    let off = toggle_request(false);
    let on = toggle_request(true);
    assert!(check(
        &off,
        toggle_answer(false, KeepWarmPolicyWire::Disabled {}, paused.clone())
    ));
    // A session turned off is never enabled, whatever the source claims.
    assert!(!check(
        &off,
        toggle_answer(false, warm, KeepWarmSourceWire::CompiledDefault {})
    ));
    // An owner disable stays the source while off.
    assert!(check(
        &off,
        toggle_answer(
            false,
            KeepWarmPolicyWire::Disabled {},
            KeepWarmSourceWire::CompiledDefault {}
        )
    ));
    assert!(check(
        &on,
        toggle_answer(true, warm, KeepWarmSourceWire::CompiledDefault {})
    ));
    // A toggle-off source never appears on an on toggle, nor an echo mismatch.
    assert!(!check(
        &on,
        toggle_answer(true, KeepWarmPolicyWire::Disabled {}, paused.clone())
    ));
    assert!(!check(
        &on,
        toggle_answer(false, KeepWarmPolicyWire::Disabled {}, paused)
    ));
    assert!(!check(
        &off,
        toggle_answer(
            false,
            KeepWarmPolicyWire::Disabled {},
            KeepWarmSourceWire::SessionToggleOff {
                inherited_every_minutes: 0,
                inherited_for_hours: 4,
            }
        )
    ));
}

#[test]
fn a_toggle_naming_a_model_is_answered_for_that_model_only() {
    let request = KeepWarmCallRequest::Session {
        session_id: sample_session(),
        secret: sample_secret(),
        operation: KeepWarmOperation::SetSessionToggle {
            enabled: true,
            model: Some(gpt()),
        },
    };
    let answer = |subject_model, source_model| KeepWarmAnswer::SessionToggle {
        session_id: sample_session(),
        enabled: true,
        effective: EffectiveKeepWarmView {
            subject: KeepWarmSubjectView {
                model: subject_model,
                ..sample_subject()
            },
            policy: KeepWarmPolicyWire::Enabled {
                every_minutes: 20,
                for_hours: 2,
            },
            source: KeepWarmSourceWire::Override {
                scope: KeepWarmScopeWire::Machine {
                    id: sample_machine(),
                },
                override_id: sample_override_id("0801"),
                model: source_model,
            },
            session_toggle_enabled: true,
        },
    };
    assert!(check(&request, answer(Some(gpt()), Some(gpt()))));
    assert!(
        !check(&request, answer(None, None)),
        "an answer resolved without the session's model is refused"
    );
    assert!(
        !check(&toggle_request(true), answer(Some(gpt()), Some(gpt()))),
        "an answer naming a model the toggle did not carry is refused"
    );
}
