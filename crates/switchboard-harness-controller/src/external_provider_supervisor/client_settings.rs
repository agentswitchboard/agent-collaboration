//! Translate one ticketed change through the same settings owner as native changes.
use super::{
    ExternalProviderSupervisor,
    provider_settings_control::{SettingControlFailure, apply},
};
use collaboration_contracts::SettingsTransportAuthority;
use collaboration_protocol::{
    ProviderIdentity, ProviderSettingName, ProviderSettingsFailureKind, ProviderSettingsSetRequest,
    SessionRef,
};
use switchboard_session_payloads::session_client::{
    ClientSetting, SessionChoices, SettingReason, SettingRefusal,
};

impl ExternalProviderSupervisor {
    pub async fn change_client_setting(
        &self,
        target: SessionRef,
        actor: ProviderIdentity,
        setting: ClientSetting,
        value: String,
        expected_model: Option<String>,
    ) -> Result<SessionChoices, SettingRefusal> {
        if setting == ClientSetting::Mode
            && value != provider_session_machines::harness_lifecycle::AUTO_PERMISSION_MODE
        {
            let catalog =
                self.owner_session_catalog(&target)
                    .await
                    .ok_or_else(|| SettingRefusal {
                        setting,
                        reason: SettingReason::NotKnown,
                        detail: "The mode list is unavailable.".into(),
                    })?;
            if !catalog
                .advertised_values(provider_session_machines::ProviderSettingKind::Mode)
                .contains(&value)
            {
                return Err(SettingRefusal {
                    setting,
                    reason: SettingReason::NotOffered,
                    detail: "The agent does not offer this mode.".into(),
                });
            }
        }
        let request = ProviderSettingsSetRequest {
            target,
            actor,
            value,
            setting: match setting {
                ClientSetting::Model => ProviderSettingName::Model,
                ClientSetting::Effort => ProviderSettingName::Effort,
                ClientSetting::Mode => ProviderSettingName::Mode,
            },
            full_access_approval_id: None,
        };
        let result = apply(
            self,
            request,
            SettingsTransportAuthority::WorkspaceTicketOwner,
            session_event_model::SettingApplicationIntent::ExplicitChange,
            expected_model,
        )
        .await
        .map_err(|error| {
            let (reason, detail) = match error {
                SettingControlFailure::ContextChanged(_) => (
                    SettingReason::NotOffered,
                    "The model changed. Choose an effort again.".to_owned(),
                ),
                SettingControlFailure::Unresolved(_) => (
                    SettingReason::NotKnown,
                    "The previous change has not settled.".to_owned(),
                ),
                SettingControlFailure::Provider(error) => (
                    match error.kind {
                        ProviderSettingsFailureKind::Busy => SettingReason::TurnRunning,
                        ProviderSettingsFailureKind::InvalidSetting => SettingReason::NotOffered,
                        ProviderSettingsFailureKind::ProviderRejected => {
                            SettingReason::AgentRefused
                        }
                        ProviderSettingsFailureKind::WrongActor => SettingReason::NeedsApproval,
                        _ => SettingReason::NotKnown,
                    },
                    error.message,
                ),
            };
            SettingRefusal {
                setting,
                reason,
                detail,
            }
        })?;
        let effective = result.effective_settings;
        Ok(SessionChoices {
            model: effective.model,
            effort: effective.effort,
            mode: effective.mode,
        })
    }
}
