use super::{
    owner_recovery::{
        PendingReplyKind, SettingHolds, SettingSeed, failed_owner_non_input_reply,
        owner_input_proved_unsent, plan_recovery_seeds, retired_restore,
    },
    tests::{fresh, input, uuid},
    *,
};
use crate::session_lifecycle_machine::{CloseOrigin, ClosePhase};
use switchboard_harness_contracts::SlotEvidence;

const RUN: SessionGeneration = SessionGeneration::from_number(7);

fn application(id: u64) -> SettingApplication {
    SettingApplication(uuid(id))
}

fn value(text: &str) -> SettingValueId {
    SettingValueId(text.into())
}

fn hold(cause: UnresolvedCause, observed: &str) -> UnresolvedSettingSnapshot {
    UnresolvedSettingSnapshot {
        cause,
        observed: value(observed),
    }
}

fn setting(kind: ProviderSettingKind, id: u64) -> OwnerSetting {
    OwnerSetting {
        kind,
        change: RunAttempt {
            generation: RUN,
            attempt: application(id),
        },
    }
}

fn pending_change(kind: ProviderSettingKind, id: u64) -> PendingReplyKind {
    PendingReplyKind::Setting {
        input: input(RUN, id).input,
        setting: setting(kind, id),
        requested: value(&format!("requested-{id}")),
    }
}

fn authorization(id: u64) -> DispatchAuthorization {
    DispatchAuthorization {
        incarnation: fresh().snapshot().owner.incarnation,
        run: RUN,
        input_id: input(RUN, id).input,
        authorization_seq: id,
        target: AuthorizationTarget::Session,
    }
}

fn plan(
    snapshot: &SessionSnapshot,
    carried: &SettingHolds,
    pending: &[PendingReplyKind],
    evidence: &OwnerEvidence,
) -> SettingHolds {
    let mut counter = 500;
    plan_recovery_seeds(snapshot, carried, pending, evidence, &mut || {
        counter += 1;
        application(counter)
    })
}

#[test]
fn queued_unsent_fast_cannot_clear_an_unrelated_in_flight_companion() {
    let kind = ProviderSettingKind::Fast;
    let mut snapshot = fresh().snapshot();
    snapshot.in_flight_settings.insert(
        kind,
        InFlightSettingSnapshot {
            application: application(1),
            observed: value("on"),
        },
    );
    let evidence = OwnerEvidence::from([(input(RUN, 2).input, OwnerInputEvidence::NeverOffered)]);

    let seeds = plan(
        &snapshot,
        &SettingHolds::default(),
        &[pending_change(kind, 2)],
        &evidence,
    );

    assert_eq!(
        seeds.settings,
        BTreeMap::from([(
            kind,
            SettingSeed {
                attempt: application(501),
                hold: hold(UnresolvedCause::OutcomeUnknown, "on"),
                requested: None,
            }
        )])
    );
}

#[test]
fn matching_unsent_application_needs_no_new_hold() {
    let kind = ProviderSettingKind::Model;
    let mut snapshot = fresh().snapshot();
    snapshot.in_flight_settings.insert(
        kind,
        InFlightSettingSnapshot {
            application: application(1),
            observed: value("old"),
        },
    );
    let evidence = OwnerEvidence::from([(
        input(RUN, 1).input,
        OwnerInputEvidence::Withdrawn {
            slots: vec![(authorization(1), SlotEvidence::Revoked)],
        },
    )]);

    let seeds = plan(
        &snapshot,
        &SettingHolds::default(),
        &[pending_change(kind, 1)],
        &evidence,
    );

    assert_eq!(seeds, SettingHolds::default());
}

#[test]
fn only_unpublished_seeds_survive_a_second_failure() {
    let mut snapshot = fresh().snapshot();
    let carried = SettingHolds {
        settings: BTreeMap::from([
            (
                ProviderSettingKind::Model,
                SettingSeed {
                    attempt: application(1),
                    hold: hold(UnresolvedCause::OutcomeUnknown, "old"),
                    requested: Some(value("new")),
                },
            ),
            (
                ProviderSettingKind::Fast,
                SettingSeed {
                    attempt: application(2),
                    hold: hold(UnresolvedCause::DefiniteFailure, "on"),
                    requested: None,
                },
            ),
        ]),
        keep_fast_off: Some(application(3)),
    };
    let recover = |snapshot: &SessionSnapshot| plan(snapshot, &carried, &[], &OwnerEvidence::new());

    assert_eq!(recover(&snapshot), carried);
    snapshot.applied_setting_seeds.insert(uuid(1));
    let mut remaining = carried.clone();
    remaining.settings.remove(&ProviderSettingKind::Model);
    assert_eq!(recover(&snapshot), remaining);
    snapshot.applied_setting_seeds.extend([uuid(2), uuid(3)]);
    assert_eq!(recover(&snapshot), SettingHolds::default());
}

#[test]
fn a_taken_retry_upgrades_only_its_own_hold_and_keeps_the_observation() {
    use ProviderSettingKind::{Effort, Fast, Model};
    let mut snapshot = fresh().snapshot();
    snapshot.keep_fast_off = true;
    snapshot.unresolved_settings = BTreeMap::from([
        (Fast, hold(UnresolvedCause::DefiniteFailure, "on")),
        (Model, hold(UnresolvedCause::DefiniteFailure, "first")),
        (Effort, hold(UnresolvedCause::OutcomeUnknown, "high")),
    ]);
    let evidence = OwnerEvidence::from([
        (
            input(RUN, 1).input,
            OwnerInputEvidence::Taken {
                slots: vec![(authorization(1), SlotEvidence::Taken)],
            },
        ),
        (input(RUN, 2).input, OwnerInputEvidence::NeverOffered),
    ]);
    let pending = [pending_change(Model, 1), pending_change(Model, 2)];

    let seeds = plan(&snapshot, &SettingHolds::default(), &pending, &evidence);

    assert_eq!(seeds.settings.len(), 3);
    assert_eq!(
        seeds.settings[&Model].hold,
        hold(UnresolvedCause::OutcomeUnknown, "first")
    );
    assert_eq!(seeds.settings[&Model].requested, Some(value("requested-1")));
    for kind in [Fast, Effort] {
        assert_eq!(
            seeds.settings[&kind].hold,
            snapshot.unresolved_settings[&kind]
        );
        assert_eq!(seeds.settings[&kind].requested, None);
    }
    let mut ids = std::collections::BTreeSet::from([seeds.keep_fast_off.unwrap().0]);
    for seed in seeds.settings.values() {
        assert!(ids.insert(seed.attempt.0));
    }
}

#[test]
fn only_positive_unsent_evidence_permits_a_not_sent_answer() {
    let kind = ProviderSettingKind::Mode;
    let change = pending_change(kind, 1);
    let setting = setting(kind, 1);
    for (answer, unsent) in [
        (
            Some(OwnerInputEvidence::Withdrawn {
                slots: vec![(authorization(1), SlotEvidence::Revoked)],
            }),
            true,
        ),
        (Some(OwnerInputEvidence::NeverOffered), true),
        (
            Some(OwnerInputEvidence::Taken {
                slots: vec![(authorization(1), SlotEvidence::Taken)],
            }),
            false,
        ),
        (
            Some(OwnerInputEvidence::NoEvidence { slots: vec![] }),
            false,
        ),
        (None, false),
    ] {
        assert_eq!(owner_input_proved_unsent(answer.as_ref()), unsent);
        let evidence = answer
            .into_iter()
            .map(|proof| (input(RUN, 1).input, proof))
            .collect();
        let expected = if unsent {
            SessionOwnerReply::SettingNotSent {
                setting,
                refusal: SessionOwnerRefusal::EffectInProgress(
                    EffectInProgress::ProviderDisconnected,
                ),
            }
        } else {
            SessionOwnerReply::SettingFinished {
                setting,
                remote: RemoteEffect::Unknown,
                save: SettingSave::NothingToSave,
            }
        };
        assert_eq!(
            failed_owner_non_input_reply(&change, &evidence),
            Some(expected)
        );
    }
}

#[test]
fn failed_close_and_restore_keep_their_exact_attempts_and_report_uncertainty() {
    let evidence = OwnerEvidence::new();
    let run = RunAttempt {
        generation: RUN,
        attempt: CloseAttempt(uuid(1)),
    };
    let attempt = RunAttempt {
        generation: RUN,
        attempt: LoadAttempt(uuid(2)),
    };
    let retired = RestoreResult {
        mode_reason: None,
        not_restored: Default::default(),
        attempt,
        phase: RestorePhase::Attempted,
        disposition: RestoreDisposition::Retired {
            failure: RestoreFailure::OutcomeUnknown,
            remote: RemoteEffect::Unknown,
        },
        observed: BTreeMap::new(),
        replay: None,
    };
    assert_eq!(retired_restore(attempt), retired);
    assert_eq!(
        failed_owner_non_input_reply(&PendingReplyKind::Restore { attempt }, &evidence),
        Some(SessionOwnerReply::RestoreFinished(retired))
    );
    assert_eq!(
        failed_owner_non_input_reply(&PendingReplyKind::Close { run }, &evidence),
        Some(SessionOwnerReply::CloseFinished {
            run,
            outcome: CloseOutcome::OutcomeUnknown
        })
    );
    for other in [PendingReplyKind::Input, PendingReplyKind::Untyped] {
        assert_eq!(failed_owner_non_input_reply(&other, &evidence), None);
    }
}

#[test]
fn restore_classification_distinguishes_an_inactive_session_from_an_active_generation() {
    let mut snapshot = fresh().snapshot();
    let attempt = LoadAttempt(uuid(8));
    let via = RestoreVia::Load;
    for (lifecycle, generation) in [
        (
            SessionLifecycle::NotLoaded { last: RUN },
            SessionGeneration::UNTRACKED,
        ),
        (
            SessionLifecycle::Loading {
                generation: RUN,
                attempt: LoadAttempt(uuid(7)),
                via,
            },
            RUN,
        ),
        (SessionLifecycle::Live { generation: RUN }, RUN),
        (
            SessionLifecycle::Closing {
                generation: RUN,
                from: CloseOrigin::Live,
                phase: ClosePhase::Freeing,
                attempt: CloseAttempt(uuid(5)),
            },
            RUN,
        ),
    ] {
        snapshot.lifecycle = lifecycle;
        assert_eq!(
            PendingReplyKind::from_command(
                &SessionOwnerCommand::Restore { attempt, via },
                &snapshot
            ),
            PendingReplyKind::Restore {
                attempt: RunAttempt {
                    generation,
                    attempt
                }
            }
        );
    }
}

#[test]
fn command_classification_keeps_the_requested_change_and_close_run() {
    use SessionOwnerCommand as Command;
    let snapshot = fresh().snapshot();
    let classify = |command| PendingReplyKind::from_command(&command, &snapshot);
    let kind = ProviderSettingKind::Effort;
    let setting = setting(kind, 1);
    let input = input(RUN, 1);
    let run = RunAttempt {
        generation: RUN,
        attempt: CloseAttempt(uuid(3)),
    };
    for command in [
        Command::Set {
            input: input.input.clone(),
            setting,
            value: value("requested-1"),
            expected_model: None,
        },
        Command::SetInContext {
            input: input.input.clone(),
            setting,
            value: value("requested-1"),
            expected_model: Some(value("model")),
            reuse_confirmed: true,
        },
    ] {
        assert_eq!(classify(command), pending_change(kind, 1));
    }
    for command in [
        Command::Close {
            generation: RUN,
            attempt: run.attempt,
        },
        Command::CloseWithCapability(CloseRequest {
            run,
            provider_supports_close: false,
        }),
    ] {
        assert_eq!(classify(command), PendingReplyKind::Close { run });
    }
    assert_eq!(
        classify(Command::WarmPrompt(input)),
        PendingReplyKind::Input
    );
    assert_eq!(
        classify(Command::AcceptSettings { generation: RUN }),
        PendingReplyKind::Untyped
    );
    assert_eq!(
        classify(Command::SeedKeepFastOff {
            attempt: application(4)
        }),
        PendingReplyKind::Untyped
    );
}

#[test]
fn missing_custody_before_publication_uses_the_last_confirmed_value() {
    let kind = ProviderSettingKind::Mode;
    let mut snapshot = fresh().snapshot();
    snapshot.settings.insert(
        kind,
        SettingEvidence {
            value: ObservedSetting::LastConfirmed(value("ask")),
            cause: None,
        },
    );
    let pending = [pending_change(kind, 1)];

    let seeds = plan(
        &snapshot,
        &SettingHolds::default(),
        &pending,
        &OwnerEvidence::new(),
    );

    assert_eq!(
        seeds.settings[&kind],
        SettingSeed {
            attempt: application(501),
            hold: hold(UnresolvedCause::OutcomeUnknown, "ask"),
            requested: Some(value("requested-1")),
        }
    );
}

#[test]
fn withdrawing_an_exact_retry_cannot_clear_prior_uncertainty() {
    let kind = ProviderSettingKind::Model;
    let mut snapshot = fresh().snapshot();
    let prior = hold(UnresolvedCause::OutcomeUnknown, "first");
    snapshot.unresolved_settings.insert(kind, prior.clone());
    snapshot.in_flight_settings.insert(
        kind,
        InFlightSettingSnapshot {
            application: application(1),
            observed: value("first"),
        },
    );
    let evidence = OwnerEvidence::from([(input(RUN, 1).input, OwnerInputEvidence::NeverOffered)]);

    let seeds = plan(
        &snapshot,
        &SettingHolds::default(),
        &[pending_change(kind, 1)],
        &evidence,
    );

    assert_eq!(seeds.settings[&kind].hold, prior);
    assert_eq!(seeds.settings[&kind].requested, None);
}
