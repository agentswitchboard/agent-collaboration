use super::*;
use crate::session_owner::{
    OwnerDeadline, OwnerEffect, OwnerEvent, RestoreDisposition, RestoreLoadReadback,
    SessionWireResult, WireOutcome,
    tests::{apply, assert_late, finish_preparation, fresh, open_wire, uuid},
};
use crate::{
    ProviderConfigOption, ProviderConfigValue, ProviderSettingChoice, ProviderSettingsCatalogRecord,
};
use std::time::Duration;
use switchboard_harness_contracts::{ReplayCompleteness, SettingApplication};

fn catalogue(kind: ProviderSettingKind, current: &str) -> Arc<ProviderSettingsCatalog> {
    Arc::new(ProviderSettingsCatalog::from_record(
        ProviderSettingsCatalogRecord {
            config_options: vec![ProviderConfigOption {
                id: kind.as_str().into(),
                name: kind.as_str().into(),
                category: Some(kind),
                current_value: ProviderConfigValue::Select(current.into()),
                choices: ["initial", "requested", "other"]
                    .map(|v| ProviderSettingChoice {
                        value: v.into(),
                        label: v.into(),
                    })
                    .to_vec(),
            }],
            ..Default::default()
        },
    ))
}

fn start_selection(
    state: &mut crate::session_owner::SessionOwnerState,
    kind: ProviderSettingKind,
) -> (RestoreRun, OwnerSetting, OwnerDeadline) {
    let run = open_wire(state, 1);
    let application = SettingApplication(uuid(2));
    let saved = RestoredSetting::Reapply {
        application,
        value: SettingValueId("requested".into()),
    };
    let model = kind == ProviderSettingKind::Model;
    let setting = OwnerSetting {
        change: RunAttempt {
            generation: run.generation,
            attempt: application,
        },
        kind,
    };
    let effects = apply(
        state,
        OwnerEvent::Wire(SessionWireResult::Restore {
            run,
            replay: Some(ReplayCompleteness::Complete),
            outcome: WireOutcome::Confirmed(RestoreLoadReadback {
                catalogue: catalogue(kind, "initial"),
                router_auto_requested: false,
                model: model.then_some(saved.clone()),
                effort: (!model).then_some(saved),
                mode: RestoredMode::Observed,
                fast_on: None,
                fast_fallback_application: Some(SettingApplication(uuid(3))),
            }),
        }),
    );
    let deadline = if model {
        OwnerDeadline::RestoreModel(run)
    } else {
        OwnerDeadline::RestoreEffort(run)
    };
    assert!(effects.contains(&OwnerEffect::Arm {
        deadline: deadline.clone(),
        budget: Duration::from_secs(30)
    }));
    assert!(effects.iter().any(|effect| match effect {
        OwnerEffect::Wire(SessionWireRequest::RestoreModel {
            setting: actual, ..
        }) => model && *actual == setting,
        OwnerEffect::Wire(SessionWireRequest::RestoreEffort {
            setting: actual, ..
        }) => !model && *actual == setting,
        _ => false,
    }));
    assert!(!state.has_pending_deadline(&OwnerDeadline::RestoreWire(run)));
    assert!(state.has_pending_deadline(&deadline));
    (run, setting, deadline)
}

#[test]
fn shared_selections_prepare_the_host_with_load_readback_and_no_writes() {
    use ProviderSettingKind::{Effort, Model};
    let saved = RestoredSetting::SharedAcrossSessions {
        value: SettingValueId("requested".into()),
    };
    let model_notice = r#"Saved model "requested" was not restored because this agent shares model across sessions. Continuing with model "initial"."#;
    let dependent_notice = r#"Saved effort "requested" was not applied because model "requested" could not be restored. Continuing with effort "other"."#;
    let effort_notice = r#"Saved effort "requested" was not restored because this agent shares effort across sessions. Continuing with effort "other"."#;
    for (model, effort, mismatch, notices) in [
        (
            "initial",
            "other",
            Some((Model, "initial")),
            vec![model_notice, dependent_notice],
        ),
        (
            "requested",
            "other",
            Some((Effort, "other")),
            vec![effort_notice],
        ),
        ("requested", "requested", None, vec![]),
    ] {
        let mut state = fresh();
        let run = open_wire(&mut state, 1);
        let mut loaded = catalogue(Model, model);
        Arc::make_mut(&mut loaded)
            .config_options
            .extend(catalogue(Effort, effort).config_options.clone());
        let effects = apply(
            &mut state,
            OwnerEvent::Wire(SessionWireResult::Restore {
                run,
                replay: Some(ReplayCompleteness::Complete),
                outcome: WireOutcome::Confirmed(RestoreLoadReadback {
                    catalogue: loaded.clone(),
                    router_auto_requested: false,
                    model: Some(saved.clone()),
                    effort: Some(saved.clone()),
                    mode: RestoredMode::Observed,
                    fast_on: None,
                    fast_fallback_application: None,
                }),
            }),
        );
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, OwnerEffect::Wire(_)))
        );
        assert!(state.ports.restore_setting_fences.is_empty());
        assert!(effects.contains(&OwnerEffect::PrepareHost {
            run,
            catalogue: loaded,
            restore_notices: notices.into_iter().map(String::from).collect(),
        }));
        if let Some((kind, actual)) = mismatch {
            assert_eq!(
                state.ports.observed[&kind],
                SettingEvidence {
                    value: ObservedSetting::Confirmed(SettingValueId(actual.into())),
                    cause: None,
                }
            );
        }
        finish_preparation(&mut state, run);
        assert!(!state.snapshot().settings_block_input);
    }
}

#[test]
fn selection_deadlines_allow_activation_and_only_the_exact_late_answer_releases_the_fence() {
    for kind in [ProviderSettingKind::Model, ProviderSettingKind::Effort] {
        let mut state = fresh();
        let (run, setting, deadline) = start_selection(&mut state, kind);
        let effects = apply(&mut state, OwnerEvent::Deadline(deadline.clone()));
        assert!(!state.has_pending_deadline(&deadline));
        assert!(effects.iter().any(|effect| matches!(
            effect,
            OwnerEffect::PrepareHost { restore_notices, .. } if restore_notices.len() == 1
        )));
        assert_eq!(
            state.ports.observed[&kind],
            SettingEvidence {
                value: ObservedSetting::Unknown,
                cause: Some(ObservationCause::NoAnswer)
            }
        );
        finish_preparation(&mut state, run);
        assert!(!state.snapshot().settings_block_input);
        let reply = |setting| {
            OwnerEvent::Wire(SessionWireResult::RestoreSetting {
                run,
                setting,
                outcome: RestoreSettingOutcome::ReportedOther(SettingValueId("other".into())),
                catalogue: Some(catalogue(kind, "other")),
            })
        };
        let mut wrong = setting;
        wrong.change.attempt = SettingApplication(uuid(4));
        assert_late(&state, reply(wrong));
        assert_eq!(
            state.ports.restore_setting_fences.get(&kind),
            Some(&(run, setting))
        );
        apply(&mut state, reply(setting));
        assert!(!state.ports.restore_setting_fences.contains_key(&kind));
        assert_eq!(
            state.ports.observed[&kind].value,
            ObservedSetting::LastConfirmed(SettingValueId("other".into()))
        );
        assert_late(&state, reply(setting));
    }
}

#[test]
fn disconnect_retires_either_selection_after_the_open_was_applied() {
    for kind in [ProviderSettingKind::Model, ProviderSettingKind::Effort] {
        let mut state = fresh();
        let (run, setting, deadline) = start_selection(&mut state, kind);
        apply(
            &mut state,
            OwnerEvent::Wire(SessionWireResult::RestoreSetting {
                run,
                setting,
                outcome: RestoreSettingOutcome::Disconnected,
                catalogue: None,
            }),
        );
        assert_eq!(
            state
                .snapshot()
                .last_restore
                .expect("restore retired")
                .disposition,
            RestoreDisposition::Retired {
                failure: RestoreFailure::Disconnected,
                remote: RemoteEffect::Applied
            }
        );
        assert!(!state.has_pending_deadline(&deadline));
        assert!(state.ports.restore_notices.is_empty());
    }
}

#[test]
fn rejection_detail_is_single_line_and_bounded_in_characters() {
    assert_eq!(
        sanitize_agent_reason("  one\n two\t  three  "),
        "one two three"
    );
    assert_eq!(sanitize_agent_reason(&"界".repeat(161)), "界".repeat(160));
}

#[test]
fn model_readback_can_require_fast_off_even_if_load_offered_no_fast_option() {
    let mut state = fresh();
    state.cell.keep_fast_off = true;
    let (run, setting, _) = start_selection(&mut state, ProviderSettingKind::Model);
    let mut updated = catalogue(setting.kind, "requested");
    Arc::make_mut(&mut updated)
        .config_options
        .push(ProviderConfigOption {
            id: "fast".into(),
            name: "Fast".into(),
            category: Some(ProviderSettingKind::Fast),
            current_value: ProviderConfigValue::Boolean(true),
            choices: vec![],
        });
    let effects = apply(
        &mut state,
        OwnerEvent::Wire(SessionWireResult::RestoreSetting {
            run,
            setting,
            outcome: RestoreSettingOutcome::Confirmed(SettingValueId("requested".into())),
            catalogue: Some(updated.clone()),
        }),
    );
    assert!(effects.iter().any(|effect| matches!(
        effect,
        OwnerEffect::Wire(SessionWireRequest::RestoreFastOff { run: actual, setting: fast, catalogue })
            if *actual == run && fast.change.attempt == SettingApplication(uuid(3)) && catalogue == &updated
    )));
}
