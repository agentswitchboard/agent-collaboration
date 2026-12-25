//! Persist applied provider effects and session metadata at one settlement boundary.
use collaboration_protocol::{
    AppliedProviderSetting, ConversationOperationFailure, ConversationOperationSettlement,
    EffectiveProviderSettings, FailedProviderSetting, FastState, MessageText,
    NotAppliedProviderSetting, OperationId, ProviderAuthenticationState, ProviderIdentity,
    ProviderOperationEffect, ProviderPromptStopReason, ProviderReconciliationState,
    ProviderRequestedPolicy, ProviderSettingName, ProviderSettingsMappingStatus,
    ProviderWorkingDirectory, SessionRef,
};
use switchboard_session_store_contracts::{
    ProviderOperationRecord, ProviderSessionRecord, ProviderSessionResumeInputs,
};
use switchboard_session_store_contracts::{SessionStoreError, SessionStoreGuard};

pub enum ProviderOperationCompletion {
    Success {
        settlement: ConversationOperationSettlement,
        target: Option<SessionRef>,
        session_record: Option<Box<ProviderSessionRecord>>,
    },
    Failure(ConversationOperationFailure),
    PromptStartFailed {
        failure: ConversationOperationFailure,
        deadline: router_clock::ClockInstant,
    },
    /// The dispatch mark failed. The admitted row remains known unsent.
    DispatchMarkNotWritten(ConversationOperationFailure),
    FailureWithSession {
        failure: ConversationOperationFailure,
        session_record: Box<ProviderSessionRecord>,
    },
    Owned {
        result: Result<ConversationOperationSettlement, ConversationOperationFailure>,
        target: SessionRef,
        saved: bool,
    },
}

pub(crate) async fn persist_provider_success(
    store: &mut dyn SessionStoreGuard,
    operation_id: &OperationId,
    target: Option<&SessionRef>,
    session_record: Option<&ProviderSessionRecord>,
    terminal_stop_reason: Option<ProviderPromptStopReason>,
    clock: &dyn router_clock::RuntimeClock,
    #[cfg(test)] observe_target: Option<&(dyn Fn(&ProviderOperationRecord) + Sync)>,
) -> Result<Option<ProviderOperationRecord>, SessionStoreError> {
    if let Some(session_record) = session_record {
        return store
            .settle_session_operation(operation_id, session_record)
            .await
            .map(|()| None);
    }
    if let Some(target) = target {
        let _target_record = store
            .record_target(operation_id, target, clock.utc_now().timestamp_millis())
            .await?;
        #[cfg(test)]
        if let Some(observe) = observe_target {
            observe(&_target_record);
        }
    }
    store
        .record_terminal(
            operation_id,
            ProviderOperationEffect::Applied,
            ProviderReconciliationState::Confirmed,
            terminal_stop_reason,
            clock.utc_now().timestamp_millis(),
        )
        .await
        .map(Some)
}

pub(crate) fn effective_settings(
    requested_policy: ProviderRequestedPolicy,
) -> EffectiveProviderSettings {
    EffectiveProviderSettings {
        not_restored: Vec::new(),
        requested_policy,
        mapping_status: ProviderSettingsMappingStatus::Unverified,
        authentication: ProviderAuthenticationState::Unverified,
        provider_permission_mode: None,
        permission_outcome: None,
        mode: None,
        model: None,
        effort: None,
        requested_mode: None,
        mode_reason: None,
        fast: None,
    }
}

/// What the agent last reported for its fast option, on the wire (D1 R11).
pub(crate) fn provider_fast_state(observed: provider_session_machines::FastObserved) -> FastState {
    match observed {
        provider_session_machines::FastObserved::Off => FastState::Off,
        provider_session_machines::FastObserved::On => FastState::On,
        provider_session_machines::FastObserved::NoOption => FastState::None,
    }
}

test_visible! {
    pub(crate) fn provider_setting_name(
        kind: provider_session_machines::ProviderSettingKind,
    ) -> ProviderSettingName {
        match kind {
            provider_session_machines::ProviderSettingKind::Mode => ProviderSettingName::Mode,
            provider_session_machines::ProviderSettingKind::Model => ProviderSettingName::Model,
            provider_session_machines::ProviderSettingKind::Effort => ProviderSettingName::Effort,
            provider_session_machines::ProviderSettingKind::Fast => ProviderSettingName::Fast,
        }
    }
}

pub(crate) fn unrestored_settings(
    choices: &std::collections::BTreeMap<
        provider_session_machines::ProviderSettingKind,
        provider_session_machines::session_owner::UnrestoredChoice,
    >,
) -> Vec<collaboration_protocol::ProviderSettingNotRestored> {
    use collaboration_protocol::{ProviderRestoreReason, ProviderSettingNotRestored};
    use provider_session_machines::session_owner::ObservationCause;
    choices
        .iter()
        .map(|(&kind, choice)| ProviderSettingNotRestored {
            setting: provider_setting_name(kind),
            wanted: choice.wanted.0.clone(),
            reason: match choice.cause {
                ObservationCause::NotOffered => ProviderRestoreReason::NotOffered,
                ObservationCause::Refused => ProviderRestoreReason::Refused,
                ObservationCause::ReportedOther => ProviderRestoreReason::ReportedOther,
                ObservationCause::Unconfirmed => ProviderRestoreReason::Unconfirmed,
                ObservationCause::NoAnswer => ProviderRestoreReason::NoAnswer,
                ObservationCause::NotInSafeModes => ProviderRestoreReason::NotInSafeModes,
                ObservationCause::FellBack => ProviderRestoreReason::AgentFellBack,
            },
        })
        .collect()
}

pub(crate) fn provider_applied_setting(
    setting: provider_session_machines::harness_lifecycle::AppliedProviderSetting,
) -> AppliedProviderSetting {
    AppliedProviderSetting {
        setting: provider_setting_name(setting.kind),
        value: setting.value,
    }
}

pub(crate) fn provider_failed_setting(
    setting: session_event_model::FailedProviderSetting,
) -> FailedProviderSetting {
    FailedProviderSetting {
        setting: provider_setting_name(setting.kind),
        value: setting.value,
        reason: setting.reason,
    }
}

pub(crate) fn provider_not_applied_setting(
    setting: provider_session_machines::harness_lifecycle::NotAppliedProviderSetting,
) -> NotAppliedProviderSetting {
    NotAppliedProviderSetting {
        setting: provider_setting_name(setting.kind),
        value: setting.value,
    }
}

pub(crate) fn optional_message_text(output: String) -> Result<Option<MessageText>, ()> {
    if output.is_empty() {
        Ok(None)
    } else {
        MessageText::try_from(output).map(Some).map_err(|_| ())
    }
}

test_visible! {
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep the admitted account with the explicit session inputs"
    )]
    pub(crate) fn provider_session_record(
        antigravity_account_id: Option<uuid::Uuid>,
        target: SessionRef,
        working_directory: ProviderWorkingDirectory,
        requested_policy: ProviderRequestedPolicy,
        created_by: ProviderIdentity,
        approver: ProviderIdentity,
        resume: ProviderSessionResumeInputs,
        updated_at_ms: i64,
    ) -> ProviderSessionRecord {
        ProviderSessionRecord {
            antigravity_account_id,
            target,
            working_directory,
            requested_policy,
            created_by,
            approver,
            updated_at_ms,
            resume,
        }
    }
}

/// What a create records for a later resume to rebuild (D1 R18; owner
/// Decision 3): the mode it asked for, the work roots its creator named, and
/// the scratch folder the Router made for it.
pub(crate) fn created_session_resume_inputs(
    requested_mode: Option<String>,
    requested_model: Option<String>,
    requested_effort: Option<String>,
    named_work_roots: Vec<ProviderWorkingDirectory>,
    scratch_folder: Option<&std::path::Path>,
) -> ProviderSessionResumeInputs {
    ProviderSessionResumeInputs {
        requested_mode,
        requested_model,
        requested_effort,
        work_roots: Some(named_work_roots),
        scratch_folder: scratch_folder
            .and_then(std::path::Path::to_str)
            .and_then(|folder| ProviderWorkingDirectory::try_from(folder.to_owned()).ok()),
    }
}

pub(crate) const fn provider_mode_reason(
    reason: provider_session_machines::session_owner::PermissionModeReason,
) -> collaboration_protocol::ProviderModeReason {
    use collaboration_protocol::ProviderModeReason as Protocol;
    use provider_session_machines::session_owner::PermissionModeReason as Runtime;
    match reason {
        Runtime::AutoNotOffered => Protocol::AutoNotOffered,
        Runtime::AgentFellBack => Protocol::AgentFellBack,
        Runtime::AutoNotRealized => Protocol::AutoNotRealized,
        Runtime::EscalationUnproven => Protocol::EscalationUnproven,
        Runtime::AutoNotApplied => Protocol::AutoNotApplied,
    }
}

pub const fn provider_auto_realization(
    realization: provider_session_machines::AutoRealization,
) -> collaboration_protocol::ProviderAutoRealization {
    use collaboration_protocol::ProviderAutoRealization as Protocol;
    use provider_session_machines::AutoRealization as Runtime;
    match realization {
        Runtime::ClassifierEscalates => Protocol::ClassifierEscalates,
        Runtime::AsksFirst => Protocol::AsksFirst,
        Runtime::Unknown => Protocol::Unknown,
    }
}

#[cfg(test)]
#[path = "provider_operation_settlement_test.rs"]
mod tests;
