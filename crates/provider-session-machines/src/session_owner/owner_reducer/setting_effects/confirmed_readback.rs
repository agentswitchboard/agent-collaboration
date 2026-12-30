use super::{
    Arc, ModelFastOutcome, ObservedSetting, OwnerResult, OwnerSetting, OwnerTransition,
    ProviderSettingKind, ProviderSettingsCatalog, RemoteEffect, SessionCellEvent,
    SessionOwnerEffect, SessionSettingEvent, SessionStoreRequest, SettingEvidence, SettingValueId,
    SettingWait,
};
use crate::session_owner::{FastReadback, SettingReadback};

impl OwnerTransition {
    pub(super) fn apply_confirmed_readback(
        &mut self,
        setting: OwnerSetting,
        readback: SettingReadback<ProviderSettingsCatalog>,
        mode_request: Option<bool>,
    ) -> OwnerResult {
        let SettingReadback {
            value,
            mut catalogue,
            fast,
            mode_reason,
        } = readback;
        if setting.kind == ProviderSettingKind::Fast {
            let keep_off = crate::provider_settings_catalog::is_fast_off_select_value(&value.0);
            self.cell_move(SessionCellEvent::KeepFastOff(keep_off))?;
        }
        self.apply_setting(
            setting,
            SessionSettingEvent::Applied {
                application: setting.change.attempt,
                value: value.clone(),
            },
        )?;
        // A mode switch can echo provider defaults for unrelated selections.
        if setting.kind == ProviderSettingKind::Mode {
            for kind in [ProviderSettingKind::Model, ProviderSettingKind::Effort] {
                if let Some(SettingEvidence {
                    value: ObservedSetting::Confirmed(current),
                    ..
                }) = self.next.ports.observed.get(&kind)
                {
                    Arc::make_mut(&mut catalogue).preserve_setting_value(kind, current);
                }
            }
        }
        self.observe_catalogue_values(&catalogue.to_session_settings())?;
        self.next.ports.observed.insert(
            setting.kind,
            SettingEvidence {
                value: ObservedSetting::Confirmed(value.clone()),
                cause: None,
            },
        );
        self.observe_companion_fast(&fast);
        if let Some(requested) = mode_request {
            self.next.ports.router_auto_requested = requested;
        }
        self.publish_accepted_catalogue(setting.change.generation, catalogue);
        if setting.kind == ProviderSettingKind::Mode {
            self.next.ports.mode_reason = mode_reason;
        }
        if setting.kind == ProviderSettingKind::Model && self.next.cell.keep_fast_off {
            self.next.ports.model_fast_readback = Some((setting, fast));
        }
        if setting.kind != ProviderSettingKind::Fast {
            self.release(SessionOwnerEffect::Store(
                SessionStoreRequest::RecordConfirmedSetting { setting, value },
            ));
            self.wait_for_setting(setting, SettingWait::Store);
        } else {
            self.reply_setting(setting, RemoteEffect::Applied, false);
        }
        Ok(())
    }

    fn observe_companion_fast(&mut self, fast: &FastReadback) {
        if self.setting_fenced(ProviderSettingKind::Fast)
            || self
                .next
                .cell
                .settings
                .get(&ProviderSettingKind::Fast)
                .is_some_and(crate::session_setting_machine::SessionSetting::outcome_unknown)
        {
            return;
        }
        let value = match fast {
            FastReadback::NotOffered => {
                self.next.ports.observed.remove(&ProviderSettingKind::Fast);
                return;
            }
            FastReadback::Off => "off",
            FastReadback::On { .. } => "on",
        };
        self.next.ports.observed.insert(
            ProviderSettingKind::Fast,
            SettingEvidence {
                value: ObservedSetting::Confirmed(SettingValueId(value.to_owned())),
                cause: None,
            },
        );
    }

    pub(super) fn finish_model_with_fast(
        &mut self,
        model: OwnerSetting,
        fast: FastReadback,
    ) -> OwnerResult {
        match fast {
            FastReadback::NotOffered => self.reply_model_fast(model, ModelFastOutcome::NotOffered),
            FastReadback::Off => self.reply_model_fast(model, ModelFastOutcome::ConfirmedOff),
            FastReadback::On { application, input } => {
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
