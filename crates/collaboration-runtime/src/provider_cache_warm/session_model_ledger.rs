#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The model each live session runs, as its owner last confirmed it.
//!
//! One ledger is shared by every endpoint's cache-warm runtime on a Mac. Each
//! runtime writes its own sessions' models from owner settings, under the
//! session's warm cell, and reads the model when it asks Central for that
//! session's policy. A session's self-toggle reads it by session id alone.
//! The model is kept as the owner confirmed it; the Host names it on the wire.
use collaboration_protocol::EndpointRef;
use provider_session_machines::{
    ProviderSettingKind, session_owner::SettingEvidence, session_setting_machine::SettingValueId,
};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
};

/// The confirmed model of every live session on this Mac, by endpoint and session.
#[derive(Default)]
pub struct SessionModelLedger {
    models: Mutex<HashMap<(EndpointRef, String), SettingValueId>>,
}

impl SessionModelLedger {
    /// Records the session's confirmed model (`None` forgets it). Returns
    /// whether the model changed, so the caller can drop whatever its cached
    /// policy assumed about the previous one.
    pub(super) fn record(
        &self,
        endpoint: &EndpointRef,
        session: &str,
        confirmed: Option<SettingValueId>,
    ) -> bool {
        let key = (endpoint.clone(), session.to_owned());
        let mut models = self.lock();
        if models.get(&key) == confirmed.as_ref() {
            return false;
        }
        match confirmed {
            Some(model) => {
                models.insert(key, model);
            }
            None => {
                models.remove(&key);
            }
        }
        true
    }

    /// The model the session last confirmed on this endpoint, if any.
    pub(super) fn model_for(
        &self,
        endpoint: &EndpointRef,
        session: &str,
    ) -> Option<SettingValueId> {
        self.lock()
            .get(&(endpoint.clone(), session.to_owned()))
            .cloned()
    }

    /// The model a local session last confirmed, found by its session id
    /// alone (as a self-toggle names its caller). Unknown when no endpoint
    /// holds it, or when two endpoints report different models for that id.
    #[must_use]
    pub fn model_for_local_session(&self, session: &str) -> Option<SettingValueId> {
        let models = self.lock();
        let mut found = models
            .iter()
            .filter(|((_, id), _)| id == session)
            .map(|(_, model)| model);
        let first = found.next()?;
        found.all(|other| other == first).then(|| first.clone())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(EndpointRef, String), SettingValueId>> {
        self.models
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The model the owner confirmed (or last confirmed) in these settings: the
/// one rule the ledger records by and a warm prompt's owner admission checks.
#[must_use]
pub fn confirmed_session_model(
    settings: &BTreeMap<ProviderSettingKind, SettingEvidence>,
) -> Option<SettingValueId> {
    provider_session_machines::session_owner::confirmed_model(settings).cloned()
}

#[cfg(test)]
#[path = "session_model_ledger_test.rs"]
mod tests;
