//! What a login refresh logs. Every field is a closed name, a number or an HTTP status:
//! no token, proof, key or answer body can reach the log through these types.

use super::coordinator_runtime::KeychainStep;
use crate::FleetCredentialError;

/// What became of the saved login item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum KeychainAction {
    /// The refresh had not used the item yet.
    Unchanged,
    /// The saved login stays and can be tried again.
    Preserved,
    /// Another program changed the item, and its version stays.
    PreservedChanged,
    /// A login saved during this refresh stays.
    PreservedNewerLogin,
    SavedSuccessor,
    MarkedLoginRequired,
    /// The Keychain call still runs, so what it does is not known yet.
    UnknownTimeout,
    /// The item could not be marked, so the refused login stays saved.
    Failed,
}

impl KeychainAction {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::Preserved => "preserved",
            Self::PreservedChanged => "preserved_changed",
            Self::PreservedNewerLogin => "preserved_newer_login",
            Self::SavedSuccessor => "saved_successor",
            Self::MarkedLoginRequired => "marked_login_required",
            Self::UnknownTimeout => "unknown_timeout",
            Self::Failed => "failed",
        }
    }
}

pub(crate) struct RefreshFailure {
    pub(crate) step: &'static str,
    pub(crate) failure_kind: &'static str,
    pub(crate) http_status: Option<u16>,
    pub(crate) keychain_action: KeychainAction,
}

impl RefreshFailure {
    pub(crate) fn log(self) {
        tracing::warn!(
            step = self.step,
            failure_kind = self.failure_kind,
            http_status = self.http_status,
            keychain_action = self.keychain_action.as_str(),
            "a step of the saved Central login's refresh did not succeed"
        );
    }
}

pub(crate) fn log_successor_saved() {
    log_saved(KeychainStep::SaveSuccessor.as_str());
}

fn log_saved(step: &'static str) {
    tracing::info!(
        step,
        keychain_action = KeychainAction::SavedSuccessor.as_str(),
        "the refreshed Central login was saved"
    );
}

/// A Keychain call that is still running when its flight or caller gives up on it.
pub(super) fn log_keychain_timeout(step: KeychainStep) {
    let (failure_kind, keychain_action) = match step {
        KeychainStep::LoadCredential => ("keychain_load_timeout", KeychainAction::Unchanged),
        KeychainStep::MarkLoginRequired | KeychainStep::SaveSuccessor => {
            ("keychain_save_timeout", KeychainAction::UnknownTimeout)
        }
    };
    RefreshFailure {
        step: step.as_str(),
        failure_kind,
        http_status: None,
        keychain_action,
    }
    .log();
}

/// How a Keychain call ended after its flight or caller had given up on it.
pub(super) fn log_late_keychain_call(step: KeychainStep, ended: Result<(), FleetCredentialError>) {
    let (failure_kind, keychain_action) = match (step, ended) {
        (KeychainStep::SaveSuccessor, Ok(())) => return log_saved(step.late_str()),
        (KeychainStep::LoadCredential, Ok(())) => {
            ("keychain_load_timeout", KeychainAction::Unchanged)
        }
        (KeychainStep::MarkLoginRequired, Ok(())) => {
            ("invalid_grant", KeychainAction::MarkedLoginRequired)
        }
        (KeychainStep::LoadCredential, Err(error)) => {
            (error.failure_kind(), KeychainAction::Unchanged)
        }
        (
            KeychainStep::MarkLoginRequired | KeychainStep::SaveSuccessor,
            Err(error @ FleetCredentialError::Changed),
        ) => (error.failure_kind(), KeychainAction::PreservedChanged),
        (KeychainStep::SaveSuccessor, Err(_)) => {
            ("keychain_save_failed", KeychainAction::Preserved)
        }
        (KeychainStep::MarkLoginRequired, Err(_)) => {
            ("keychain_save_failed", KeychainAction::Failed)
        }
    };
    RefreshFailure {
        step: step.late_str(),
        failure_kind,
        http_status: None,
        keychain_action,
    }
    .log();
}
