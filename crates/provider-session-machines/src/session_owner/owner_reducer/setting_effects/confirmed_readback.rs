use super::{
    Arc, FastFollowUp, ModelFastOutcome, OwnerResult, OwnerSetting, OwnerTransition,
    ProviderSettingKind, ProviderSettingsCatalog, RemoteEffect, SessionCellEvent,
    SessionOwnerEffect, SessionSettingEvent, SessionStoreRequest, SettingReadback, SettingValueId,
    SettingWait,
};
impl OwnerTransition {
    pub(super) fn apply_confirmed_readback(
        &mut self,
        setting: OwnerSetting,
        readback: SettingReadback<ProviderSettingsCatalog>,
        mode_request: Option<bool>,
    ) -> OwnerResult {
        let SettingReadback {
            value: confirmed,
            catalogue,
            fast,
            mode_reason,
        } = readback;
        let catalogue = self.merged_readback(catalogue);
        // Notifications can supersede the live value without changing
        // which request the setter acknowledged.
        let value = catalogue
            .setting_value(setting.kind)
            .unwrap_or_else(|| confirmed.clone());
        if setting.kind == ProviderSettingKind::Fast {
            let keep_off = crate::provider_settings_catalog::is_fast_off_select_value(&value.0);
            self.cell_move(SessionCellEvent::KeepFastOff(keep_off))?;
        }
        self.apply_setting(
            setting,
            SessionSettingEvent::Applied {
                application: setting.change.attempt,
                value,
            },
        )?;
        if let Some(requested) = mode_request {
            self.next.ports.router_auto = requested.into();
        }
        self.next.ports.last_confirmed_catalogue = Some(Arc::clone(&catalogue));
        let observed_fast = catalogue.fast_observed();
        self.publish_accepted_catalogue(setting.change.generation, catalogue, None)?;
        if setting.kind == ProviderSettingKind::Mode {
            self.next.ports.mode_reason = mode_reason;
        }
        if setting.kind == ProviderSettingKind::Model && self.next.cell.keep_fast_off {
            self.next.ports.model_fast_readback = Some((setting, observed_fast, fast));
        }
        if setting.kind != ProviderSettingKind::Fast {
            self.release(SessionOwnerEffect::Store(
                SessionStoreRequest::RecordConfirmedSetting {
                    setting,
                    value: confirmed,
                },
            ));
            self.wait_for_setting(setting, SettingWait::Store);
        } else {
            self.reply_setting(setting, RemoteEffect::Applied, false);
        }
        Ok(())
    }

    pub(super) fn finish_model_with_fast(
        &mut self,
        model: OwnerSetting,
        fast: crate::FastObserved,
        follow_up: Option<FastFollowUp>,
    ) -> OwnerResult {
        match fast {
            crate::FastObserved::NoOption => {
                self.reply_model_fast(model, ModelFastOutcome::NotOffered)
            }
            crate::FastObserved::Off => {
                self.reply_model_fast(model, ModelFastOutcome::ConfirmedOff)
            }
            crate::FastObserved::On => {
                let Some(FastFollowUp { application, input }) = follow_up else {
                    self.reply_model_fast(model, ModelFastOutcome::Unconfirmed);
                    return Ok(());
                };
                if self.setting_fenced(ProviderSettingKind::Fast) {
                    self.reply_model_fast(model, ModelFastOutcome::Unconfirmed);
                } else {
                    let setting = OwnerSetting {
                        change: crate::session_owner::RunAttempt {
                            generation: model.change.generation,
                            attempt: application,
                        },
                        kind: ProviderSettingKind::Fast,
                    };
                    self.next.setting = None;
                    self.next.ports.model_fast_after = Some((model, setting));
                    self.start_setting(input, setting, SettingValueId("off".to_owned()))?;
                }
            }
        }
        Ok(())
    }
}
#[cfg(test)]
#[path = "confirmed_readback_test.rs"]
mod tests;
