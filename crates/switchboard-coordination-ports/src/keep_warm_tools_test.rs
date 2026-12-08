#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;

fn sample_caller() -> SessionId {
    "fixture-caller".parse().expect("caller")
}

fn set_arguments(
    scope: KeepWarmScopeInput,
    model: Option<&str>,
    policy: KeepWarmPolicyInput,
) -> KeepWarmSetArguments {
    KeepWarmSetArguments {
        caller_session_id: sample_caller(),
        scope,
        harness: HarnessKind::Cursor,
        model: model.map(str::to_owned),
        policy,
    }
}

#[test]
fn set_arguments_validate_cadence_bounds() {
    let enabled = |every_minutes| KeepWarmPolicyInput::Enabled {
        every_minutes,
        for_hours: 4,
    };
    assert!(
        set_arguments(KeepWarmScopeInput::Org { id: None }, None, enabled(30))
            .into_request()
            .is_ok()
    );
    assert!(matches!(
        set_arguments(KeepWarmScopeInput::Org { id: None }, None, enabled(0)).into_request(),
        Err(KeepWarmToolRefusal::InvalidArguments { .. })
    ));
    assert!(matches!(
        set_arguments(
            KeepWarmScopeInput::Machine { id: None },
            None,
            KeepWarmPolicyInput::Disabled {}
        )
        .into_request(),
        Ok(KeepWarmRequest::Set {
            policy: KeepWarmPolicyWire::Disabled {},
            model: None,
            ..
        })
    ));
}

#[test]
fn a_named_model_is_normalized_and_refused_at_session_scope_or_when_blank() {
    let Ok(KeepWarmRequest::Set { model, .. }) = set_arguments(
        KeepWarmScopeInput::Machine { id: None },
        Some("  GPT-5 "),
        KeepWarmPolicyInput::Disabled {},
    )
    .into_request() else {
        panic!("a machine model override is valid");
    };
    assert_eq!(model.as_ref().map(KeepWarmModelWire::as_str), Some("gpt-5"));

    let session = KeepWarmScopeInput::Session {
        id: "019f0000-0000-7000-8000-000000000003".parse().unwrap(),
    };
    assert!(matches!(
        set_arguments(
            session.clone(),
            Some("gpt-5"),
            KeepWarmPolicyInput::Disabled {}
        )
        .into_request(),
        Err(KeepWarmToolRefusal::InvalidArguments { .. })
    ));
    assert!(matches!(
        KeepWarmClearArguments {
            caller_session_id: sample_caller(),
            scope: session,
            harness: HarnessKind::Cursor,
            model: Some("gpt-5".to_owned()),
        }
        .into_request(),
        Err(KeepWarmToolRefusal::InvalidArguments { .. })
    ));
    assert!(matches!(
        KeepWarmEffectiveArguments {
            caller_session_id: sample_caller(),
            session_id: "019f0000-0000-7000-8000-000000000003".parse().unwrap(),
            model: Some("   ".to_owned()),
        }
        .into_request(),
        Err(KeepWarmToolRefusal::InvalidArguments { .. })
    ));
}

#[test]
fn the_toggle_is_a_write_on_the_caller_itself_and_not_an_owner_socket_tool() {
    let request = KeepWarmToggleArguments {
        caller_session_id: sample_caller(),
        enabled: false,
        model: Some(" Composer-1 ".to_owned()),
    }
    .into_request()
    .expect("a toggle with a model is valid");
    assert_eq!(
        request,
        KeepWarmRequest::SetSessionToggle {
            enabled: false,
            model: KeepWarmModelWire::normalize("composer-1").ok(),
        }
    );
    assert!(request.is_write());
    assert!(!KEEP_WARM_OWNER_SOCKET_TOOLS.contains(&"keep_warm_toggle"));
    assert!(
        KEEP_WARM_TOOLS
            .iter()
            .any(|(name, _)| *name == "keep_warm_toggle")
    );
}

#[test]
fn list_arguments_reject_out_of_range_limit() {
    let list = |limit| KeepWarmListArguments {
        caller_session_id: sample_caller(),
        after: None,
        limit: Some(limit),
    };
    for limit in [0, 101] {
        assert!(matches!(
            list(limit).into_request(),
            Err(KeepWarmToolRefusal::InvalidArguments { .. })
        ));
    }
    assert!(list(25).into_request().is_ok());
}

#[test]
fn public_help_and_descriptions_omit_internal_decision_ids() {
    assert!(!KEEP_WARM_CLI_HELP.contains("D99"));
    for (_, description) in KEEP_WARM_TOOLS {
        assert!(!description.contains("D99"));
    }
}
