#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;

fn sample_caller() -> SessionId {
    "fixture-caller".parse().expect("caller")
}

#[test]
fn set_arguments_validate_cadence_bounds() {
    let valid = KeepWarmSetArguments {
        caller_session_id: sample_caller(),
        scope: KeepWarmScopeInput::Org { id: None },
        harness: HarnessKind::Claude,
        policy: KeepWarmPolicyInput::Enabled {
            every_minutes: 30,
            for_hours: 4,
        },
    };
    assert!(valid.into_request().is_ok());

    let out_of_range = KeepWarmSetArguments {
        caller_session_id: sample_caller(),
        scope: KeepWarmScopeInput::Org { id: None },
        harness: HarnessKind::Claude,
        policy: KeepWarmPolicyInput::Enabled {
            every_minutes: 0,
            for_hours: 4,
        },
    };
    assert!(matches!(
        out_of_range.into_request(),
        Err(KeepWarmToolRefusal::InvalidArguments { .. })
    ));

    let disabled = KeepWarmSetArguments {
        caller_session_id: sample_caller(),
        scope: KeepWarmScopeInput::Machine { id: None },
        harness: HarnessKind::Cursor,
        policy: KeepWarmPolicyInput::Disabled {},
    };
    assert!(matches!(
        disabled.into_request(),
        Ok(KeepWarmRequest::Set {
            policy: KeepWarmPolicyWire::Disabled {},
            ..
        })
    ));
}

#[test]
fn list_arguments_reject_out_of_range_limit() {
    let zero = KeepWarmListArguments {
        caller_session_id: sample_caller(),
        after: None,
        limit: Some(0),
    };
    assert!(matches!(
        zero.into_request(),
        Err(KeepWarmToolRefusal::InvalidArguments { .. })
    ));

    let over_max = KeepWarmListArguments {
        caller_session_id: sample_caller(),
        after: None,
        limit: Some(101),
    };
    assert!(matches!(
        over_max.into_request(),
        Err(KeepWarmToolRefusal::InvalidArguments { .. })
    ));

    let ok = KeepWarmListArguments {
        caller_session_id: sample_caller(),
        after: None,
        limit: Some(25),
    };
    assert!(ok.into_request().is_ok());
}

#[test]
fn public_help_and_descriptions_omit_internal_decision_ids() {
    assert!(!KEEP_WARM_CLI_HELP.contains("D99"));
    for (_, description) in KEEP_WARM_TOOLS {
        assert!(!description.contains("D99"));
    }
}
