//! Plan the settings and caller replies that survive a session owner failure.
//! The Host supplies custody evidence and creates identities for new seeds.

use super::{
    CloseOutcome, EffectInProgress, ObservedSetting, OwnerEvidence, OwnerInputEvidence,
    OwnerSetting, RemoteEffect, RestoreDisposition, RestoreFailure, RestorePhase, RestoreResult,
    RunAttempt, SessionOwnerCommand, SessionOwnerRefusal, SessionOwnerReply, SessionSnapshot,
    UnresolvedSettingSnapshot,
};
use crate::{
    ProviderSettingKind, SessionGeneration,
    session_lifecycle_machine::{CloseAttempt, LoadAttempt, SessionLifecycle},
    session_setting_machine::{SettingApplication, SettingValueId, UnresolvedCause},
};
use session_event_model::InputId;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SettingHolds {
    pub settings: BTreeMap<ProviderSettingKind, SettingSeed>,
    pub keep_fast_off: Option<SettingApplication>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettingSeed {
    pub attempt: SettingApplication,
    pub hold: UnresolvedSettingSnapshot,
    pub requested: Option<SettingValueId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PendingReplyKind {
    Input,
    Restore {
        attempt: RunAttempt<LoadAttempt>,
    },
    Close {
        run: RunAttempt<CloseAttempt>,
    },
    Setting {
        input: InputId,
        setting: OwnerSetting,
        requested: SettingValueId,
    },
    Untyped,
}

impl PendingReplyKind {
    #[must_use]
    pub fn from_command(command: &SessionOwnerCommand, snapshot: &SessionSnapshot) -> Self {
        use SessionOwnerCommand as Command;
        match command {
            Command::Restore { attempt, .. } => Self::Restore {
                attempt: RunAttempt {
                    generation: match snapshot.lifecycle {
                        SessionLifecycle::NotLoaded { .. } => SessionGeneration::UNTRACKED,
                        SessionLifecycle::Loading { generation, .. }
                        | SessionLifecycle::Live { generation }
                        | SessionLifecycle::Closing { generation, .. } => generation,
                    },
                    attempt: *attempt,
                },
            },
            Command::Close {
                generation,
                attempt,
            } => Self::Close {
                run: RunAttempt {
                    generation: *generation,
                    attempt: *attempt,
                },
            },
            Command::CloseWithCapability(request) => Self::Close { run: request.run },
            Command::Set {
                input,
                setting,
                value,
                ..
            }
            | Command::SetInContext {
                input,
                setting,
                value,
                ..
            } => Self::Setting {
                input: input.clone(),
                setting: *setting,
                requested: value.clone(),
            },
            Command::Prompt { .. }
            | Command::PromptWithSkills { .. }
            | Command::Steer { .. }
            | Command::SteerExisting { .. }
            | Command::PlaceDelivery { .. }
            | Command::QueueColdDelivery { .. }
            | Command::WarmPrompt(_) => Self::Input,
            Command::Create { .. }
            | Command::DependOnRestore { .. }
            | Command::CancelTurn { .. }
            | Command::CancelQueued { .. }
            | Command::CancelOperation { .. }
            | Command::CancelSetting { .. }
            | Command::AcceptSettings { .. }
            | Command::SeedSettingHold { .. }
            | Command::SeedKeepFastOff { .. } => Self::Untyped,
        }
    }
}

#[must_use]
pub fn owner_input_proved_unsent(evidence: Option<&OwnerInputEvidence>) -> bool {
    matches!(
        evidence,
        Some(OwnerInputEvidence::Withdrawn { .. } | OwnerInputEvidence::NeverOffered)
    )
}

#[must_use]
pub fn retired_restore(attempt: RunAttempt<LoadAttempt>) -> RestoreResult {
    RestoreResult {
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
    }
}

#[must_use]
pub fn failed_owner_non_input_reply(
    pending: &PendingReplyKind,
    evidence: &OwnerEvidence,
) -> Option<SessionOwnerReply> {
    match pending {
        PendingReplyKind::Setting { input, setting, .. } => {
            if owner_input_proved_unsent(evidence.get(input)) {
                Some(SessionOwnerReply::SettingNotSent {
                    setting: *setting,
                    refusal: SessionOwnerRefusal::EffectInProgress(
                        EffectInProgress::ProviderDisconnected,
                    ),
                })
            } else {
                Some(SessionOwnerReply::SettingFinished {
                    setting: *setting,
                    remote: RemoteEffect::Unknown,
                    save: super::SettingSave::NothingToSave,
                })
            }
        }
        PendingReplyKind::Close { run } => Some(SessionOwnerReply::CloseFinished {
            run: *run,
            outcome: CloseOutcome::OutcomeUnknown,
        }),
        PendingReplyKind::Restore { attempt } => Some(SessionOwnerReply::RestoreFinished(
            retired_restore(*attempt),
        )),
        PendingReplyKind::Input | PendingReplyKind::Untyped => None,
    }
}

/// Keep unpublished seeds and reconstruct published holds from the last snapshot.
/// Assign one fresh application per replacement command after combining evidence.
#[must_use]
pub fn plan_recovery_seeds(
    snapshot: &SessionSnapshot,
    carried: &SettingHolds,
    pending_non_inputs: &[PendingReplyKind],
    evidence: &OwnerEvidence,
    next_attempt: &mut impl FnMut() -> SettingApplication,
) -> SettingHolds {
    let mut seeds = carried.clone();
    // A published seed has handed authority to the cell, even after a later Set or Accept.
    seeds
        .settings
        .retain(|_, seed| !snapshot.applied_setting_seeds.contains(&seed.attempt.0));
    seeds.keep_fast_off = seeds
        .keep_fast_off
        .filter(|id| !snapshot.applied_setting_seeds.contains(&id.0));
    if snapshot.keep_fast_off {
        seeds.keep_fast_off = Some(next_attempt());
    }
    let mut holds = snapshot.unresolved_settings.clone();
    for (&kind, in_flight) in &snapshot.in_flight_settings {
        // A queued change of the same kind says nothing about a companion
        // change already on the wire. Only its own application can clear it.
        let proved_unsent = pending_non_inputs.iter().any(|pending| {
            matches!(pending, PendingReplyKind::Setting { input, setting, .. }
                if setting.kind == kind && setting.change.attempt == in_flight.application
                    && owner_input_proved_unsent(evidence.get(input)))
        });
        if !proved_unsent {
            holds.insert(
                kind,
                UnresolvedSettingSnapshot {
                    cause: UnresolvedCause::OutcomeUnknown,
                    observed: in_flight.observed.clone(),
                },
            );
        }
    }

    // A take may precede snapshot publication. Preserve the last observation
    // even when the new request upgrades a definite refusal to uncertainty.
    let mut requests = BTreeMap::new();
    for pending in pending_non_inputs {
        if let PendingReplyKind::Setting {
            input,
            setting,
            requested,
        } = pending
            && !owner_input_proved_unsent(evidence.get(input))
        {
            let kind = setting.kind;
            requests.insert(kind, requested.clone());
            holds
                .entry(kind)
                .and_modify(|hold| hold.cause = UnresolvedCause::OutcomeUnknown)
                .or_insert_with(|| UnresolvedSettingSnapshot {
                    cause: UnresolvedCause::OutcomeUnknown,
                    observed: last_observation(snapshot, &seeds, kind),
                });
        }
    }

    for (kind, hold) in holds {
        seeds.settings.insert(
            kind,
            SettingSeed {
                attempt: next_attempt(),
                hold,
                requested: requests.remove(&kind),
            },
        );
    }
    seeds
}

fn last_observation(
    snapshot: &SessionSnapshot,
    carried: &SettingHolds,
    kind: ProviderSettingKind,
) -> SettingValueId {
    if let Some(seed) = carried.settings.get(&kind) {
        return seed.hold.observed.clone();
    }
    match snapshot.settings.get(&kind).map(|evidence| &evidence.value) {
        Some(ObservedSetting::Confirmed(value) | ObservedSetting::LastConfirmed(value)) => {
            value.clone()
        }
        Some(ObservedSetting::Unknown) | None => SettingValueId(String::new()),
    }
}
