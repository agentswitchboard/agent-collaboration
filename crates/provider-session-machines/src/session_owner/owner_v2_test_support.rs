//! Shared input histories and exact reply assertions for the controller campaigns.
use super::tests::open_wire;
pub(super) use super::tests::{
    apply_pending as deliver, assert_late, finish_preparation as prepare_live, fresh as new_owner,
    input as owner_input, mark_prompt as dispatch_mark, uuid as fixture_id,
};
use super::*;
use session_event_model::StopReason;

pub(super) fn assert_refusal(
    owner: &SessionOwnerState,
    command: SessionOwnerCommand,
    expected: SessionOwnerRefusal,
) {
    let result = owner.decide(OwnerMailboxEvent {
        owner: owner.snapshot().owner,
        event: OwnerEvent::Command(command),
    });
    assert!(
        matches!(&result, Err(SessionOwnerRejection::Refused(actual)) if *actual == expected),
        "expected {expected:?}, got {result:?}"
    );
}

pub(super) fn restore_on_wire(
    owner: &mut SessionOwnerState,
    attempt: u64,
    mode: RestoredMode,
) -> (RunAttempt<LoadAttempt>, Vec<OwnerEffect>) {
    let run = open_wire(owner, attempt);
    let effects = deliver(
        owner,
        OwnerEvent::Wire(SessionWireResult::Restore {
            run,
            replay: Some(switchboard_harness_contracts::ReplayCompleteness::Complete),
            outcome: WireOutcome::Confirmed(RestoreLoadReadback {
                model: None,
                effort: None,
                fast_fallback_application: None,
                catalogue: super::tests::auto_catalogue(),
                router_auto_requested: false,
                mode,
                fast_on: None,
            }),
        }),
    );
    (run, effects)
}

pub(super) fn prompt_command(
    input: &OwnerInput,
    admission: PromptAdmission,
) -> SessionOwnerCommand {
    SessionOwnerCommand::Prompt {
        input: input.clone(),
        admission,
    }
}

pub(super) fn exact_offer(
    effects: &[OwnerEffect],
    expected: &AuthorizedWork,
) -> DispatchAuthorization {
    let offers: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            OwnerEffect::Authorize {
                authorization,
                work,
            } => Some((authorization, work)),
            _ => None,
        })
        .collect();
    assert_eq!(
        offers.len(),
        1,
        "expected an exact offer for {expected:?}: {offers:?}"
    );
    assert_eq!(offers[0].1, expected);
    offers[0].0.clone()
}

pub(super) fn prompt_end(stop_reason: StopReason) -> PromptCompletion {
    PromptCompletion {
        turn_usage: None,
        stop_reason,
        local_cause: None,
        response: String::new(),
    }
}

pub(super) fn usable_prompt(
    owner: &mut SessionOwnerState,
    input: &OwnerInput,
    admission: PromptAdmission,
) {
    deliver(owner, OwnerEvent::Command(prompt_command(input, admission)));
    let authorized = exact_offer(
        &deliver(owner, dispatch_mark(input)),
        &AuthorizedWork::Prompt(input.clone()),
    );
    deliver(
        owner,
        OwnerEvent::Dispatch(DispatchResult::Taken(authorized.clone())),
    );
    deliver(
        owner,
        OwnerEvent::Dispatch(DispatchResult::PromptFinished {
            authorization: authorized,
            outcome: WireOutcome::Confirmed(prompt_end(StopReason::EndTurn)),
        }),
    );
}

pub(super) fn send_setting(
    owner: &mut SessionOwnerState,
    input: OwnerInput,
    value: &SettingValueId,
) -> (OwnerSetting, DispatchAuthorization) {
    let setting = OwnerSetting {
        change: RunAttempt {
            generation: input.generation,
            attempt: SettingApplication(input.operation),
        },
        kind: ProviderSettingKind::Model,
    };
    let effects = deliver(
        owner,
        OwnerEvent::Command(SessionOwnerCommand::Set {
            input: input.input.clone(),
            setting,
            value: value.clone(),
            expected_model: None,
        }),
    );
    let key = exact_offer(
        &effects,
        &AuthorizedWork::Setting {
            input_id: input.input,
            setting,
            value: value.clone(),
        },
    );
    deliver(
        owner,
        OwnerEvent::Dispatch(DispatchResult::Taken(key.clone())),
    );
    (setting, key)
}

pub(super) fn check_setting_reply(
    effects: &[OwnerEffect],
    setting: OwnerSetting,
    remote: RemoteEffect,
    saved: bool,
) {
    let replies: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            OwnerEffect::Reply(reply) => Some(reply.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        replies,
        [SessionOwnerReply::SettingFinished {
            setting,
            remote,
            saved
        }]
    );
}
