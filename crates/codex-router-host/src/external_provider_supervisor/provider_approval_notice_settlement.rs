#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! How one approval-notice submission on its exact run ended: the settlement the notice queue
//! records (`approvals/R53`), and what a batch handed back waits for before it is tried again.

use collaboration_protocol::ProviderOperationEffect;
use provider_session_machines::{
    approval_notice_queue::DrainSettlement, session_owner::RevokeReason,
};

use crate::session_owner_calls::InputAcceptance;
use switchboard_harness_controller::external_provider_supervisor::provider_owner_delivery::ObservedRunSubmissionError;

/// How one submission ended, and what a hand-back waits for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in super::super) struct SubmissionEnding {
    pub(in super::super) settlement: DrainSettlement,
    /// The run was idle but an earlier send on the session still held its binding. That hold
    /// is not in the run's snapshot, so a batch handed back also waits for its release. Only
    /// this refusal wakes on a release: it reserves nothing, so it never wakes itself.
    pub(in super::super) wait_for_hold_release: bool,
    /// The run itself was busy, so its owner took nothing in and the run is as it was. An
    /// input the owner took and then handed back is not this: that can change the run.
    pub(in super::super) run_was_busy: bool,
}

impl SubmissionEnding {
    /// An ending found before anything was submitted.
    pub(super) const fn before_submission(settlement: DrainSettlement) -> Self {
        Self {
            settlement,
            wait_for_hold_release: false,
            run_was_busy: false,
        }
    }
}

/// How the submission `result` ended.
pub(super) fn submission_ending(
    result: Result<&InputAcceptance, &ObservedRunSubmissionError>,
) -> SubmissionEnding {
    SubmissionEnding {
        settlement: drain_settlement(result),
        wait_for_hold_release: result.is_err_and(ObservedRunSubmissionError::earlier_send_held),
        run_was_busy: result.is_err_and(ObservedRunSubmissionError::run_was_busy),
    }
}

/// The queue's settlement for the submission `result`.
pub(super) fn drain_settlement(
    result: Result<&InputAcceptance, &ObservedRunSubmissionError>,
) -> DrainSettlement {
    match result {
        Ok(
            InputAcceptance::Started
            | InputAcceptance::ProviderStarted
            | InputAcceptance::Steered { .. },
        ) => DrainSettlement::Accepted,
        Ok(InputAcceptance::Unsent {
            reason: Some(RevokeReason::NotLoaded),
        }) => DrainSettlement::Terminal,
        // The owner settled the input with no effect and no reason to wait for (its dispatch
        // mark could not be written, or the send was refused before it reached the agent):
        // nothing was sent, and trying again at once would end the same way. Central keeps
        // the notices.
        Ok(InputAcceptance::Unsent { reason: None }) => DrainSettlement::Definite,
        Ok(
            InputAcceptance::Unsent {
                reason:
                    Some(
                        RevokeReason::EarlierOutcomeUnknown { .. }
                        | RevokeReason::EarlierSendInFlight { .. }
                        | RevokeReason::BeingClosed
                        | RevokeReason::RestoreDidNotActivate
                        | RevokeReason::QueueCancelled
                        | RevokeReason::QueueClosed
                        | RevokeReason::QueueConnectionLost
                        | RevokeReason::DeliveryEvidenceUnavailable
                        | RevokeReason::SkillSelectionChanged
                        | RevokeReason::SettingsUnresolved
                        | RevokeReason::RunReplaced
                        | RevokeReason::NamedSteerRunReplaced
                        | RevokeReason::Cancelled
                        | RevokeReason::Closed
                        | RevokeReason::EnqueueExpired
                        | RevokeReason::RecordingBehind(_)
                        | RevokeReason::ConnectionLost
                        | RevokeReason::TurnEnded
                        | RevokeReason::NamedSteerTurnChanged { .. }
                        | RevokeReason::NoActiveTurn
                        | RevokeReason::ProviderSteerRefused
                        | RevokeReason::ProviderSteerNeedsPrompt
                        | RevokeReason::ProviderWaitsForAnswer,
                    ),
            }
            | InputAcceptance::QueuePlanChanged,
        ) => DrainSettlement::BusyRace,
        // The run itself was busy (not idle when submitted, its owner busy with an effect or a
        // setting change, or an earlier send still holding the binding): it took nothing, and
        // the batch waits for its next idle boundary. An admission that ran out of time says
        // nothing about the run, which may be idle: a definite refusal, and Central keeps the
        // notices.
        Err(error) if error.run_was_busy() => DrainSettlement::BusyRace,
        Err(error)
            if error
                .failure()
                .is_some_and(|failure| failure.effect == ProviderOperationEffect::None) =>
        {
            DrainSettlement::Definite
        }
        Ok(InputAcceptance::Unknown | InputAcceptance::Queued) | Err(_) => {
            DrainSettlement::Uncertain
        }
    }
}
