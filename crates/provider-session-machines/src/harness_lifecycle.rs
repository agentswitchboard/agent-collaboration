//! The controller's payloads and ports for a session harness.

use crate::{
    ProviderSettingsCatalog,
    session_owner::{OwnerEvent, RestorePreparation, SessionWireResult, WireOutcome},
};
use session_event_model::{
    CapabilityReport, ProviderAuthStatus, ProviderOffers, ProviderSettingFailureReason,
    SessionEvent, SessionSettings, TurnOutcome, TypedItemFact,
};
use std::marker::PhantomData;
use std::sync::Arc;
use switchboard_harness_contracts::{LoadAttempt, OwnerSetting, RunAttempt};

pub use switchboard_harness_contracts::{
    AUTO_PERMISSION_MODE, AcceptedRunSettings, ActivationRefusal, ActivationSetup,
    AppliedProviderSetting, ApprovalLease, ApprovalLeaseBinding, ApprovalLeaseRefusalReason,
    BeforeOfferApprovalLeaseRefusal, CallbackAdmission, CatalogueFact, CatalogueRequest, CloseFact,
    CloseUncertainty, CreateAttempt, CreateRegistration, CreatedSettingsFailure, CreatedSetupFact,
    CreatedSetupReport, CreationEffect, EventPort, EventRefusal, EventSendFuture, ExactTurn,
    FastRequest, HandOverRefusal, HarnessCallbackIngress, HarnessContent, HarnessLifecyclePayloads,
    HarnessOwnerEvents, HarnessOwnerRecovery, HarnessProvider, HarnessSessionId, Held,
    HeldOpeningKind, InvalidRequestedSetting, LifecycleEventPort, LifecycleFact, LifecycleMove,
    LifecycleRefusal, LifecycleReply, McpSessionAuth, NotAppliedProviderSetting,
    ObservedRunActivity, ObservedTurnApprovalLeaseRefusal, OpenAttempt, OpenRequest, OpenSetup,
    OpeningFact, OpeningFailure, OwnerHarnessBinding, PermissionModeReport, ReplayCompleteness,
    RequestedProviderSettings, ReservedReply, RestoreLoadReadback, RestoreSettingOutcome,
    RestoreSettingRefusal, RestoredOpening, RestoredSetting, RunRetirement, SessionWorkRoots,
    SettingAttempt, SettingFact, SetupReport, SlotEvidence, StreamTurn, TransportRun, WorkReply,
};

pub struct SessionHarnessPayloads<ApprovalContext>(PhantomData<fn() -> ApprovalContext>);

impl<ApprovalContext: Send + 'static> HarnessLifecyclePayloads
    for SessionHarnessPayloads<ApprovalContext>
{
    type Event = SessionEvent;
    type ItemFact = TypedItemFact;
    type SkillView = ProviderOffers;
    type TurnOutcome = TurnOutcome;
    type Capabilities = CapabilityReport;
    type AuthStatus = ProviderAuthStatus;
    type Settings = SessionSettings;
    type SettingFailureReason = ProviderSettingFailureReason;
    type ApprovalContext = ApprovalContext;
}

pub use crate::session_owner::SessionObservation;

pub type SessionLifecycleFact =
    LifecycleFact<SessionEvent, ProviderOffers, TurnOutcome, TypedItemFact>;
pub type SessionLifecyclePort =
    LifecycleEventPort<SessionEvent, ProviderOffers, TurnOutcome, TypedItemFact>;
pub type SessionCreatedSetupFact =
    CreatedSetupFact<CapabilityReport, SessionSettings, ProviderSettingFailureReason>;

#[must_use]
pub fn owner_event_for_close(fact: CloseFact) -> OwnerEvent {
    let (run, outcome) = match fact {
        CloseFact::Closed { run } => (run, WireOutcome::Confirmed(())),
        CloseFact::RefusedStillLive { run } => (run, WireOutcome::Refused),
        CloseFact::NotOffered { run } => {
            return OwnerEvent::Wire(SessionWireResult::CloseNotSent(run));
        }
        CloseFact::Unknown { run, .. } => (run, WireOutcome::Unknown),
    };
    OwnerEvent::Wire(SessionWireResult::Close { run, outcome })
}

#[must_use]
pub fn owner_event_for_restore_setting(fact: SettingFact) -> OwnerEvent {
    let catalogue = |record| Arc::new(ProviderSettingsCatalog::from_record(record));
    match fact {
        SettingFact::NotSent { restore, setting } => {
            owner_event_for_unsent_restore_setting(restore, setting)
        }
        SettingFact::Setting {
            restore: run,
            setting,
            outcome,
            catalogue: record,
        } => OwnerEvent::Wire(SessionWireResult::RestoreSetting {
            run,
            setting,
            outcome,
            catalogue: record.map(catalogue),
        }),
        SettingFact::Mode {
            restore: run,
            setting,
            outcome,
            catalogue: record,
        } => OwnerEvent::Wire(SessionWireResult::RestoreMode {
            run,
            setting,
            outcome,
            catalogue: record.map(catalogue),
        }),
        SettingFact::FastOff {
            restore: run,
            setting,
            observation,
            catalogue: record,
        } => OwnerEvent::Prepare(RestorePreparation::FastOff {
            run,
            setting,
            observation,
            catalogue: record.map(catalogue),
        }),
    }
}

#[must_use]
pub fn owner_event_for_unsent_restore_setting(
    run: RunAttempt<LoadAttempt>,
    setting: OwnerSetting,
) -> OwnerEvent {
    use switchboard_harness_contracts::{
        ObservationCause, ObservedSetting, ProviderSettingKind, RestoreModeOutcome, SettingEvidence,
    };
    if matches!(
        setting.kind,
        ProviderSettingKind::Model | ProviderSettingKind::Effort
    ) {
        OwnerEvent::Wire(SessionWireResult::RestoreSetting {
            run,
            setting,
            outcome: RestoreSettingOutcome::Unconfirmed,
            catalogue: None,
        })
    } else if setting.kind == ProviderSettingKind::Fast {
        OwnerEvent::Prepare(RestorePreparation::FastOff {
            run,
            setting,
            catalogue: None,
            observation: SettingEvidence {
                value: ObservedSetting::Unknown,
                cause: Some(ObservationCause::Unconfirmed),
            },
        })
    } else {
        OwnerEvent::Wire(SessionWireResult::RestoreMode {
            run,
            setting,
            outcome: RestoreModeOutcome::Unconfirmed,
            catalogue: None,
        })
    }
}

#[cfg(test)]
#[path = "harness_lifecycle_test.rs"]
mod tests;
