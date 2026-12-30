use super::{
    ModelFastOutcome, OwnerResult, OwnerSetting, OwnerTransition, ProviderSettingKind,
    RemoteEffect, SessionCellEvent, SessionDeadline, SessionOwnerEffect, SessionOwnerReply,
    SessionSettingEvent, SettingWait,
};

impl OwnerTransition {
    pub(super) fn reply_queued_setting_unsent(&mut self, setting: OwnerSetting) {
        self.release(SessionOwnerEffect::Reply(
            SessionOwnerReply::SettingFinished {
                setting,
                remote: RemoteEffect::None,
                saved: false,
            },
        ));
    }

    pub(super) fn apply_setting(
        &mut self,
        setting: OwnerSetting,
        event: SessionSettingEvent,
    ) -> OwnerResult {
        // A successful setter confirms the catalogue's selections for a
        // later first request. Opening values and incidental Fast values do
        // not seed recovery. Existing holds always stay with their cell.
        let initial = match (&event, setting.kind) {
            (
                SessionSettingEvent::SetRequested { .. },
                ProviderSettingKind::Mode
                | ProviderSettingKind::Model
                | ProviderSettingKind::Effort,
            ) => self
                .next
                .ports
                .last_confirmed_catalogue
                .as_ref()
                .and_then(|c| c.setting_value(setting.kind)),
            _ => None,
        };
        self.cell_move(SessionCellEvent::Setting {
            kind: setting.kind,
            initial,
            event,
        })?;
        Ok(())
    }

    pub(super) fn wait_for_setting(&mut self, setting: OwnerSetting, wait: SettingWait) {
        self.next.setting = Some((setting, wait));
        self.release(SessionOwnerEffect::ArmDeadline(SessionDeadline::Setting {
            setting,
            wait,
        }));
    }

    pub(super) fn reply_setting(
        &mut self,
        setting: OwnerSetting,
        remote: RemoteEffect,
        saved: bool,
    ) {
        if let Some((model, _)) = self
            .next
            .ports
            .model_fast_after
            .take_if(|(_, fast)| *fast == setting)
        {
            let fast = match remote {
                RemoteEffect::Applied => ModelFastOutcome::ConfirmedOff,
                RemoteEffect::None => ModelFastOutcome::Refused,
                RemoteEffect::Unknown => ModelFastOutcome::Unconfirmed,
            };
            self.reply_model_fast(model, fast);
            return;
        }
        self.next.setting = None;
        self.release(SessionOwnerEffect::Reply(
            SessionOwnerReply::SettingFinished {
                setting,
                remote,
                saved,
            },
        ));
    }

    pub(super) fn reply_model_fast(&mut self, setting: OwnerSetting, fast: ModelFastOutcome) {
        self.next.setting = None;
        self.release(SessionOwnerEffect::Reply(
            SessionOwnerReply::ModelFastFinished { setting, fast },
        ));
    }
}
