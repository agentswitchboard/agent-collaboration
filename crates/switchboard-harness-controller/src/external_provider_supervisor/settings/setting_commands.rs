use super::{
    ExternalProviderSupervisor, ProviderSettingsSetRequest, SettingControlFailure,
    SettingsTransportAuthority, apply,
};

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
            SettingControlFailure::ContextChanged(_) => CommandFailure::SettingsContextChanged,
            SettingControlFailure::Unresolved(_) => CommandFailure::SettingsUnresolved,
            SettingControlFailure::Provider(error) => match error.kind {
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
