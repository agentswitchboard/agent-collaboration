//! The ACP reader and the setter reply task run independently. Number their
//! reports here, while JSON-RPC batch members are still in provider order.
use agent_client_protocol::schema::v1::{RequestId, SessionNotification};
use provider_session_machines::provider_settings_catalog::ProviderSettingsUpdate;
use provider_session_machines::{ProviderSettingKind, ProviderSettingsCatalog};
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) const FRAME: &str = "_routerSettingsFrame";

#[derive(Default)]
pub(crate) struct SettingsIngress {
    next: u64,
    pending: BTreeMap<RequestId, SettingReports>,
}

#[derive(Default)]
pub(crate) struct SettingReports {
    session: String,
    reply: Option<u64>,
    mode: Option<(u64, Value)>,
    options: Option<(u64, Value)>,
}

impl SettingsIngress {
    pub(crate) fn register(&mut self, id: RequestId, session: String) {
        self.pending.insert(
            id,
            SettingReports {
                session,
                ..Default::default()
            },
        );
    }

    pub(crate) fn take(&mut self, id: &RequestId) -> Option<SettingReports> {
        self.pending.remove(id)
    }

    pub(crate) fn observe(
        &mut self,
        value: &mut Value,
        request_id: fn(&serde_json::Map<String, Value>) -> Option<RequestId>,
    ) -> bool {
        if let Some(batch) = value.as_array_mut() {
            let mut changed = false;
            for entry in batch {
                changed |= self.entry(entry, request_id);
            }
            changed
        } else {
            self.entry(value, request_id)
        }
    }

    fn entry(
        &mut self,
        entry: &mut Value,
        request_id: fn(&serde_json::Map<String, Value>) -> Option<RequestId>,
    ) -> bool {
        let Some(message) = entry.as_object_mut() else {
            return false;
        };
        if !message.contains_key("method") {
            if let Some(id) = request_id(message)
                && let Some(reports) = self.pending.get_mut(&id)
                && reports.reply.is_none()
            {
                self.next += 1;
                reports.reply = Some(self.next);
            }
            return false;
        }
        if message.get("method").and_then(Value::as_str) != Some("session/update")
            || message.contains_key("id")
        {
            return false;
        }
        let Some(params) = message.get_mut("params") else {
            return false;
        };
        let mode = match params
            .pointer("/update/sessionUpdate")
            .and_then(Value::as_str)
        {
            Some("current_mode_update") => true,
            Some("config_option_update") => false,
            _ => return false,
        };
        let Some(session) = params.get("sessionId").and_then(Value::as_str) else {
            return false;
        };
        self.next += 1;
        // The SDK can deliver the reply before it schedules the session reader.
        // Carry the two latest reports with that request until its task runs.
        for reports in self
            .pending
            .values_mut()
            .filter(|reports| reports.session == session)
        {
            let latest = if mode {
                &mut reports.mode
            } else {
                &mut reports.options
            };
            *latest = Some((self.next, params.clone()));
        }
        params[FRAME] = Value::from(self.next);
        true
    }
}

impl SettingReports {
    pub(crate) fn apply(
        self,
        catalogue: &mut ProviderSettingsCatalog,
        kind: ProviderSettingKind,
        behavior: &dyn crate::ProviderBehavior,
    ) {
        let Some(frame) = self.reply else { return };
        // Companion options inherit their request snapshot's position. A
        // notification since that snapshot takes precedence, even if its
        // task runs after this reply. Only the target gets a new position.
        catalogue.reported_at.insert(kind, frame);
        for (number, params) in [self.options, self.mode].into_iter().flatten() {
            if let Ok(notification) = serde_json::from_value::<SessionNotification>(params)
                && let Some(update) = crate::provider_settings_catalog_codec::decode_settings_update(
                    &notification.update,
                    behavior,
                )
            {
                catalogue.apply_update(ProviderSettingsUpdate::Ordered {
                    frame: number,
                    update: Box::new(update),
                });
            }
        }
    }
}
