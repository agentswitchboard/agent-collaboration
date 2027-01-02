use super::{
    CollaborationClient, HarnessKind, KeepWarmEffectiveArguments, KeepWarmEffectiveOutput,
    KeepWarmPolicyInput, KeepWarmPolicyWire, KeepWarmScopeInput, KeepWarmSetArguments,
    KeepWarmSetOutput, KeepWarmToolResult,
};
use switchboard_coordination_ports::keep_warm_tools::{CentralSessionId, SessionId};
pub(super) async fn assert_model_override(
    client: &CollaborationClient,
    caller_id: &SessionId,
    central_id: &CentralSessionId,
    registered_harness: HarnessKind,
) -> Result<(), Box<dyn std::error::Error>> {
    // 4c. A machine model override applies to a lookup naming that model only.
    let model_set = client
        .keep_warm_set(KeepWarmSetArguments {
            caller_session_id: caller_id.clone(),
            scope: KeepWarmScopeInput::Machine { id: None },
            harness: registered_harness,
            model: Some(" GPT-5 ".to_owned()),
            policy: KeepWarmPolicyInput::Disabled {},
        })
        .await?;
    assert!(
        matches!(
            &model_set,
            KeepWarmToolResult::Returned(KeepWarmSetOutput { override_row })
                if override_row.model.as_ref().map(|model| model.as_str()) == Some("gpt-5")
        ),
        "expected the gpt-5 model override, got {model_set:?}"
    );
    for (model, expected) in [
        (Some("gpt-5".to_owned()), KeepWarmPolicyWire::Disabled {}),
        (
            None,
            KeepWarmPolicyWire::Enabled {
                every_minutes: 4,
                max_pings: 3,
            },
        ),
    ] {
        let resolved = client
            .keep_warm_effective(KeepWarmEffectiveArguments {
                caller_session_id: caller_id.clone(),
                session_id: central_id.as_str().parse()?,
                model: model.clone(),
            })
            .await?;
        assert!(
            matches!(
                &resolved,
                KeepWarmToolResult::Returned(KeepWarmEffectiveOutput { effective })
                    if effective.policy == expected
            ),
            "expected {expected:?} for model {model:?}, got {resolved:?}"
        );
    }

    Ok(())
}
