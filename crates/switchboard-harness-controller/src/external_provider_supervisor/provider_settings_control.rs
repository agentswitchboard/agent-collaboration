//! Immediate settings actions use the durable Session inventory for authority.

use provider_session_machines::{ProviderSettingKind, harness_lifecycle::AUTO_PERMISSION_MODE};

use super::ExternalProviderSupervisor;
use crate::provider_operation_settlement::effective_settings;
use collaboration_contracts::{
    FullAccessApproval, SettingsDecision, SettingsTransportAuthority,
    authorize_running_session_setting,
};
use collaboration_protocol::{
    ProviderIdentity, ProviderSettingName, ProviderSettingsAcceptRequest, ProviderSettingsFailure,
    ProviderSettingsFailureKind, ProviderSettingsMappingStatus, ProviderSettingsResult,
    ProviderSettingsSetRequest, SessionRef,
};
use provider_session_machines::session_lifecycle_answers::state_answer;
use provider_session_machines::session_owner::SettingSave;
use switchboard_session_store_contracts::ProviderSessionRecord;

test_visible! {
    #[expect(
        clippy::result_large_err,
        reason = "The typed failure retains the full published operation payload."
    )]
    pub(crate) async fn set(
        supervisor: &ExternalProviderSupervisor,
        request: ProviderSettingsSetRequest,
        transport: SettingsTransportAuthority,
    ) -> Result<ProviderSettingsResult, ProviderSettingsFailure> {
        match apply(
            supervisor,
            request,
            transport,
            session_event_model::SettingApplicationIntent::ExplicitChange,
            None,
        )
        .await
        {
            Ok(result) => Ok(result),
            Err(SettingControlFailure::Provider(error) | SettingControlFailure::AppliedNotSaved(error)) => Err(*error),
            Err(
                SettingControlFailure::ContextChanged(target)
                | SettingControlFailure::Unresolved(target),
            ) => Err(failure(
                ProviderSettingsFailureKind::Unavailable,
                &target,
                "setting context unavailable",
            )),
        }
    }
}

pub(crate) enum SettingControlFailure {
    AppliedNotSaved(Box<ProviderSettingsFailure>),
    Provider(Box<ProviderSettingsFailure>),
    ContextChanged(SessionRef),
    Unresolved(SessionRef),
}
impl From<ProviderSettingsFailure> for SettingControlFailure {
    fn from(error: ProviderSettingsFailure) -> Self {
        Self::Provider(Box::new(error))
    }
}

fn save_failure_message(save: SettingSave) -> Option<String> {
    use provider_session_machines::session_owner::{SettingSavePending, SettingSaveRefusal};
    match save {
        SettingSave::Saved | SettingSave::NothingToSave => None,
        SettingSave::NotSaved(reason) => {
            let reason = match reason {
                SettingSaveRefusal::MissingRecord => "this Mac has no saved record of the session",
                SettingSaveRefusal::DamagedRecord => "the saved record of the session is damaged",
                SettingSaveRefusal::ChangedRecord => "the saved record changed at the same time",
                SettingSaveRefusal::OfferRefused => "the Router is stopping or this session was taken over",
                SettingSaveRefusal::EarlierOutcomeUnknown => "an earlier step of this session has no known result",
            };
            Some(format!(
                "the agent applied the setting, but it cannot be saved: {reason}. The earlier value returns at the next load"
            ))
        }
        SettingSave::Unconfirmed(SettingSavePending::Database) => Some(
            concat!(
                "the agent applied the setting, but this Mac's session database did not accept the save. ",
                "The Router keeps the choice and saves it before this session is used again. ",
                "You do not need to repeat it. ",
                "If the Router is killed before that, the earlier value returns at the next load"
            ).into(),
        ),
        SettingSave::Unconfirmed(SettingSavePending::AwaitingReceipt) => Some(
            concat!(
                "the agent applied the setting, and the save is not finished yet. ",
                "The Router goes on with it. ",
                "You do not need to repeat it. ",
                "If the Router is killed before that, the earlier value returns at the next load"
            ).into(),
        ),
    }
}

pub(crate) async fn apply(
    supervisor: &ExternalProviderSupervisor,
    request: ProviderSettingsSetRequest,
    transport: SettingsTransportAuthority,
    intent: session_event_model::SettingApplicationIntent,
    expected_model: Option<String>,
) -> Result<ProviderSettingsResult, SettingControlFailure> {
    // The settings authority decides; the Host only uses the Mac owner's
    // approval at Central when told to (D76, D119 P1, R004).
    let (record, decision) = authorize_session_settings(
        supervisor,
        transport,
        &request.target,
        &request.actor,
        Some((request.setting, request.value.as_str())),
        match request.full_access_approval_id {
            Some(_) => FullAccessApproval::Presented,
            None => FullAccessApproval::NotPresented,
        },
    )
    .await?;
    if let (SettingsDecision::ApplyAfterApprovalUsed(_), Some(approval_id)) =
        (decision, &request.full_access_approval_id)
    {
        supervisor
            .inner
            .authority
            .use_elevation_approval(&request.target, approval_id, &request.value)
            .await?;
    }
    if request.value.trim().is_empty() {
        return Err(ProviderSettingsFailure {
            kind: ProviderSettingsFailureKind::InvalidSetting,
            stage: None,
            target: Some(request.target.clone()),
            message: "setting value must be nonempty".into(),
            setting: Some(request.setting),
            value: Some(request.value.clone()),
            advertised: Vec::new(),
        }
        .into());
    }
    use provider_session_machines::{
        session_lifecycle_machine::SessionLifecycle,
        session_owner::{
            OwnerSetting, RemoteEffect, RunAttempt, SessionOwnerCommand, SessionOwnerRefusal,
            SessionOwnerRejection, SessionOwnerReply,
        },
        session_setting_machine::{SettingApplication, SettingValueId},
    };
    supervisor
        .inner
        .ensure_session_pin(&request.target)
        .await
        .map_err(|_| {
            failure(
                ProviderSettingsFailureKind::Unavailable,
                &request.target,
                "provider connection is unavailable",
            )
        })?;
    let owner = supervisor.session_owner_for(&request.target).map_err(|_| {
        failure(
            ProviderSettingsFailureKind::Unavailable,
            &request.target,
            "provider connection is unavailable",
        )
    })?;
    let lifecycle = owner.snapshots().borrow().lifecycle;
    let SessionLifecycle::Live { generation } = lifecycle else {
        return Err(failure(
            ProviderSettingsFailureKind::NotFound,
            &request.target,
            &state_answer(&lifecycle),
        )
        .into());
    };
    let kind = match request.setting {
        ProviderSettingName::Mode => provider_session_machines::ProviderSettingKind::Mode,
        ProviderSettingName::Model => provider_session_machines::ProviderSettingKind::Model,
        ProviderSettingName::Effort => provider_session_machines::ProviderSettingKind::Effort,
        ProviderSettingName::Fast => provider_session_machines::ProviderSettingKind::Fast,
    };
    if intent == session_event_model::SettingApplicationIntent::ExplicitChange
        && !(kind == provider_session_machines::ProviderSettingKind::Mode
            && request.value == AUTO_PERMISSION_MODE)
        && let Some(advertised) = owner
            .catalog()
            .await
            .and_then(|catalog| catalog.unavailable_selection(kind, &request.value))
    {
        return Err(ProviderSettingsFailure {
            kind: ProviderSettingsFailureKind::InvalidSetting,
            stage: Some(collaboration_protocol::ConversationOperationFailureStage::Validation),
            target: Some(request.target),
            message: if kind == provider_session_machines::ProviderSettingKind::Fast {
                "fast is not offered for the current model"
            } else {
                "setting value is not offered for this session"
            }
            .to_owned(),
            setting: Some(request.setting),
            value: Some(request.value),
            advertised,
        }
        .into());
    }
    let correlation = uuid::Uuid::now_v7();
    let setting = OwnerSetting {
        change: RunAttempt {
            generation,
            attempt: SettingApplication(correlation),
        },
        kind,
    };
    let input = session_event_model::InputId::generate();
    let value = SettingValueId(request.value.clone());
    let command = match intent {
        session_event_model::SettingApplicationIntent::ExplicitChange => {
            owner.expect_confirmed_setting(setting, request.value.clone());
            SessionOwnerCommand::Set {
                input,
                setting,
                value,
                expected_model: expected_model.map(SettingValueId),
            }
        }
        session_event_model::SettingApplicationIntent::TurnContext => {
            if matches!(
                kind,
                provider_session_machines::ProviderSettingKind::Model
                    | provider_session_machines::ProviderSettingKind::Effort
            ) {
                owner.expect_confirmed_setting(setting, request.value.clone());
            }
            SessionOwnerCommand::SetInContext {
                input,
                setting,
                value,
                expected_model: expected_model.map(SettingValueId),
                reuse_confirmed: supervisor
                    .inner
                    .for_session(&request.target)
                    .is_some_and(|binding| binding.connection.reuses_setting_confirmation(kind)),
            }
        }
    };
    let applied = owner
        .settle(correlation, command)
        .await
        .map_err(|error| match error {
            crate::session_owner_door::OwnerDoorError::Refused {
                rejection:
                    SessionOwnerRejection::Refused(SessionOwnerRefusal::SettingContextChanged),
                ..
            } => SettingControlFailure::ContextChanged(request.target.clone()),
            crate::session_owner_door::OwnerDoorError::Refused {
                rejection: SessionOwnerRejection::Refused(SessionOwnerRefusal::SettingsUnresolved),
                ..
            } => SettingControlFailure::Unresolved(request.target.clone()),
            crate::session_owner_door::OwnerDoorError::OwnerStopped => ProviderSettingsFailure {
                kind: ProviderSettingsFailureKind::OutcomeUnknown,
                target: Some(request.target.clone()),
                setting: Some(crate::provider_operation_settlement::provider_setting_name(kind)),
                value: Some(request.value.clone()),
                stage: None,
                advertised: Vec::new(),
                message: "session controller stopped before the setting change settled; outcome is unknown".into(),
            }.into(),
            other => failure(
                ProviderSettingsFailureKind::Busy,
                &request.target,
                &super::provider_owner_operations::derived_owner_refusal(&other)
                    .unwrap_or_else(|| other.to_string()),
            )
            .into(),
        })?;
    let (remote, save) = match applied.reply {
        SessionOwnerReply::SettingKept { .. } => {
            let snapshot=owner.snapshots().borrow().clone();
            let mut answer=result(request.target,record,snapshot_settings(&snapshot));
            answer.effective_settings.mode_reason=snapshot.mode_reason.map(crate::provider_operation_settlement::provider_mode_reason);
            return Ok(answer);
        }
        SessionOwnerReply::SettingFinished { remote, save, .. } => (remote, save),
        SessionOwnerReply::ModelFastFinished { fast, save, .. } => {
            use provider_session_machines::session_owner::ModelFastOutcome;
            let failure = match fast {
                ModelFastOutcome::NotOffered => Some((
                    ProviderSettingsFailureKind::InvalidSetting,
                    "fast is not offered for the current model",
                )),
                ModelFastOutcome::Refused => Some((
                    ProviderSettingsFailureKind::ProviderRejected,
                    "the provider refused fast off after the model change",
                )),
                ModelFastOutcome::Unconfirmed => Some((
                    ProviderSettingsFailureKind::OutcomeUnknown,
                    "the provider did not confirm fast off after the model change",
                )),
                ModelFastOutcome::ConfirmedOff => None,
            };
            if let Some((kind, message)) = failure {
                let mut message = message.to_owned();
                if let Some(warning) = save_failure_message(save) {
                    message.push_str(". ");
                    message.push_str(&warning);
                }
                return Err(ProviderSettingsFailure {
                    kind,
                    stage: Some(
                        collaboration_protocol::ConversationOperationFailureStage::Settlement,
                    ),
                    target: Some(request.target),
                    message,
                    setting: Some(ProviderSettingName::Fast),
                    value: Some("off".to_owned()),
                    advertised: Vec::new(),
                }
                .into());
            }
            (RemoteEffect::Applied, save)
        }
        SessionOwnerReply::SettingNotSent {
            refusal: SessionOwnerRefusal::SettingContextChanged,
            ..
        } => return Err(SettingControlFailure::ContextChanged(request.target)),
        SessionOwnerReply::SettingNotSent {
            refusal: SessionOwnerRefusal::SettingsUnresolved,
            ..
        } => return Err(SettingControlFailure::Unresolved(request.target)),
        SessionOwnerReply::SettingNotSent {
            refusal: SessionOwnerRefusal::EffectInProgress(
                provider_session_machines::session_owner::EffectInProgress::ProviderDisconnected,
            ), ..
        } => return Err(failure(
            ProviderSettingsFailureKind::Unavailable,
            &request.target,
            "setting change was not sent before the session controller restarted; send again",
        ).into()),
        SessionOwnerReply::SettingNotSent { .. } => (RemoteEffect::None, SettingSave::NothingToSave),
        _ => {
            return Err(failure(
                ProviderSettingsFailureKind::Unavailable,
                &request.target,
                "the session owner returned another result",
            )
            .into());
        }
    };
    match remote {
        RemoteEffect::Unknown => {
            return Err(setting_outcome_unknown(&request.target, kind, request.value).into());
        }
        RemoteEffect::None => {
            return Err(failure(
                ProviderSettingsFailureKind::ProviderRejected,
                &request.target,
                "the provider did not apply the setting",
            )
            .into());
        }
        RemoteEffect::Applied => {}
    }
    if let Some(message) = save_failure_message(save) {
        return Err(SettingControlFailure::AppliedNotSaved(Box::new(
            ProviderSettingsFailure {
                kind: ProviderSettingsFailureKind::Unavailable,
                stage: Some(collaboration_protocol::ConversationOperationFailureStage::Settlement),
                target: Some(request.target),
                setting: Some(request.setting),
                value: Some(request.value),
                message,
                advertised: Vec::new(),
            },
        )));
    }
    let snapshot = owner.snapshots().borrow().clone();
    if let Some(expected) = snapshot.projection.settings.as_ref()
        && let Ok(board_session) = ProviderIdentity::session_to_board(&request.target)
    {
        let confirmed = supervisor
            .inner
            .owner_hub
            .wait_for_applied_settings(&board_session, expected)
            .await;
        if !confirmed {
            return Err(ProviderSettingsFailure {
                kind: ProviderSettingsFailureKind::Unavailable,
                stage: None,
                target: Some(request.target),
                message: "provider applied the setting, but local session projection did not confirm it before the wait expired"
                    .into(),
                setting: Some(request.setting),
                value: Some(request.value),
                advertised: Vec::new(),
            }
            .into());
        }
    }
    let observed = snapshot_settings(&snapshot);
    Ok(result(request.target, record, observed))
}
#[expect(
    clippy::result_large_err,
    reason = "The typed failure retains the full published operation payload."
)]
pub(crate) async fn accept(
    supervisor: &ExternalProviderSupervisor,
    request: ProviderSettingsAcceptRequest,
    transport: SettingsTransportAuthority,
) -> Result<ProviderSettingsResult, ProviderSettingsFailure> {
    let (record, _decision) = authorize_session_settings(
        supervisor,
        transport,
        &request.target,
        &request.actor,
        None,
        FullAccessApproval::NotPresented,
    )
    .await?;
    use provider_session_machines::{
        session_lifecycle_machine::SessionLifecycle, session_owner::SessionOwnerCommand,
    };
    supervisor
        .inner
        .ensure_session_pin(&request.target)
        .await
        .map_err(|_| {
            failure(
                ProviderSettingsFailureKind::Unavailable,
                &request.target,
                "provider connection is unavailable",
            )
        })?;
    let owner = supervisor.session_owner_for(&request.target).map_err(|_| {
        failure(
            ProviderSettingsFailureKind::Unavailable,
            &request.target,
            "provider connection is unavailable",
        )
    })?;
    let lifecycle = owner.snapshots().borrow().lifecycle;
    let SessionLifecycle::Live { generation } = lifecycle else {
        return Err(failure(
            ProviderSettingsFailureKind::NotFound,
            &request.target,
            &state_answer(&lifecycle),
        ));
    };
    owner
        .admit(SessionOwnerCommand::AcceptSettings { generation })
        .await
        .map_err(|error| {
            failure(
                ProviderSettingsFailureKind::OutcomeUnknown,
                &request.target,
                &error.to_string(),
            )
        })?;
    let observed = snapshot_settings(&owner.snapshots().borrow());
    Ok(result(request.target, record, observed))
}

#[expect(
    clippy::result_large_err,
    reason = "The typed failure retains the full published operation payload."
)]
async fn authorize_session_settings(
    supervisor: &ExternalProviderSupervisor,
    transport: SettingsTransportAuthority,
    target: &SessionRef,
    actor: &ProviderIdentity,
    setting: Option<(ProviderSettingName, &str)>,
    approval: FullAccessApproval,
) -> Result<(ProviderSessionRecord, SettingsDecision), ProviderSettingsFailure> {
    let record = supervisor
        .inner
        .store
        .lock()
        .await
        .session_record(target)
        .await
        .map_err(|_| {
            failure(
                ProviderSettingsFailureKind::Unavailable,
                target,
                "provider Session inventory is unavailable",
            )
        })?
        .ok_or_else(|| {
            failure(
                ProviderSettingsFailureKind::NotFound,
                target,
                "provider Session is unknown",
            )
        })?;
    let decision = authorize_running_session_setting(
        transport,
        supervisor.owner_human_id(),
        supervisor.mode_policy(&target.endpoint),
        target,
        &record.created_by,
        &record.approver,
        actor,
        setting,
        approval,
    )?;
    Ok((record, decision))
}

fn result(
    target: SessionRef,
    record: ProviderSessionRecord,
    observed: provider_session_machines::EffectiveProviderSettings,
) -> ProviderSettingsResult {
    let mut effective = effective_settings(record.requested_policy);
    effective.mapping_status = ProviderSettingsMappingStatus::Verified;
    effective.mode = observed.mode;
    effective.model = observed.model;
    effective.effort = observed.effort;
    effective.fast = observed
        .fast
        .map(crate::provider_operation_settlement::provider_fast_state);
    ProviderSettingsResult {
        target,
        effective_settings: effective,
    }
}

test_visible! {
    pub(crate) fn setting_outcome_unknown(
        target: &SessionRef,
        setting: ProviderSettingKind,
        value: String,
    ) -> ProviderSettingsFailure {
        ProviderSettingsFailure {
            kind: ProviderSettingsFailureKind::OutcomeUnknown,
            stage: None,
            target: Some(target.clone()),
            message: "provider setting outcome is unknown; Session remains gated".into(),
            setting: Some(crate::provider_operation_settlement::provider_setting_name(
                setting,
            )),
            value: Some(value),
            advertised: Vec::new(),
        }
    }
}

pub fn failure(
    kind: ProviderSettingsFailureKind,
    target: &SessionRef,
    message: &str,
) -> ProviderSettingsFailure {
    ProviderSettingsFailure {
        kind,
        stage: None,
        target: Some(target.clone()),
        message: message.into(),
        setting: None,
        value: None,
        advertised: Vec::new(),
    }
}

impl ExternalProviderSupervisor {
    pub fn set_owner_human_id(&self, owner: message_board::HumanId) {
        let _ = self.inner.owner_human_id.set(owner);
    }

    pub(crate) fn owner_human_id(&self) -> Option<&message_board::HumanId> {
        self.inner.owner_human_id.get()
    }

    pub async fn apply_setting_command(
        &self,
        request: ProviderSettingsSetRequest,
        intent: session_event_model::SettingApplicationIntent,
        expected_model: Option<String>,
    ) -> Result<(), collaboration_contracts::CommandFailure> {
        use collaboration_contracts::CommandFailure;

        apply(
            self,
            request,
            SettingsTransportAuthority::OwnerSocket,
            intent,
            expected_model,
        )
        .await
        .map(|_| ())
        .map_err(|error| match error {
            SettingControlFailure::AppliedNotSaved(error) => CommandFailure::AppliedNotSaved {
                message: error.message,
            },
            SettingControlFailure::ContextChanged(_) => CommandFailure::SettingsContextChanged,
            SettingControlFailure::Unresolved(_) => CommandFailure::SettingsUnresolved,
            SettingControlFailure::Provider(error) => match error.kind {
                collaboration_protocol::ProviderSettingsFailureKind::WrongActor
                    if error.setting == Some(ProviderSettingName::Mode)
                        && error.target.as_ref().is_some_and(|target| {
                            matches!(
                                self.mode_policy(&target.endpoint),
                                collaboration_contracts::ModePolicy::Custom(_)
                            )
                        }) =>
                {
                    CommandFailure::ModeNotAllowed {
                        message: error.message,
                    }
                }
                collaboration_protocol::ProviderSettingsFailureKind::WrongActor => {
                    CommandFailure::UnauthorizedActor
                }
                collaboration_protocol::ProviderSettingsFailureKind::NotFound => {
                    CommandFailure::SessionNotFound
                }
                collaboration_protocol::ProviderSettingsFailureKind::Busy => CommandFailure::Busy,
                collaboration_protocol::ProviderSettingsFailureKind::InvalidSetting => {
                    CommandFailure::InvalidSetting {
                        advertised: error.advertised,
                    }
                }
                _ => CommandFailure::ProviderFailure,
            },
        })
    }
}

test_visible! {
    pub(crate) fn snapshot_settings(
        snapshot: &provider_session_machines::session_owner::SessionSnapshot,
    ) -> provider_session_machines::EffectiveProviderSettings {
        use provider_session_machines::{ProviderSettingKind, session_owner::ObservedSetting};
        let current = |kind| {
            snapshot
                .settings
                .get(&kind)
                .and_then(|evidence| match &evidence.value {
                    ObservedSetting::Confirmed(value) => Some(value.0.clone()),
                    _ => None,
                })
        };
        provider_session_machines::EffectiveProviderSettings {
            mode: current(ProviderSettingKind::Mode),
            model: current(ProviderSettingKind::Model),
            effort: current(ProviderSettingKind::Effort),
            fast: current(ProviderSettingKind::Fast).map(|value| {
                if provider_session_machines::provider_settings_catalog::is_fast_off_select_value(
                    &value,
                ) {
                    provider_session_machines::FastObserved::Off
                } else {
                    provider_session_machines::FastObserved::On
                }
            }),
        }
    }
}
