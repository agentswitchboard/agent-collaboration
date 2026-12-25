//! An endpoint retains each requested mode across connection replacements.
//! Create and restore derive session folders from endpoint roots and the stored request.

pub mod session_work_roots;

use self::session_work_roots::ProviderWorkRoots;
use provider_session_machines::harness_lifecycle::{
    AUTO_PERMISSION_MODE, OpenSetup, PermissionModeReport, SessionWorkRoots,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use switchboard_session_store_contracts::ProviderSessionResumeInputs;

test_visible! {
    /// A session's requested mode and why the agent's mode differs, for show.
    #[derive(Clone, Debug, Default, Eq, PartialEq)]
    pub(crate) struct RequestedModeRecord {
        pub requested_mode: Option<String>,
        pub mode_reason: Option<collaboration_protocol::ProviderModeReason>,
    }
}

impl RequestedModeRecord {
    fn from_report(report: &PermissionModeReport) -> Self {
        Self {
            requested_mode: report.requested.clone(),
            mode_reason: report
                .reason
                .map(crate::provider_operation_settlement::provider_mode_reason),
        }
    }
}

test_visible! {
    #[derive(Debug, Default)]
    pub(crate) struct BindingSessionSetup {
        requested_modes: Mutex<HashMap<String, RequestedModeRecord>>,
    }
}

impl BindingSessionSetup {
    pub fn record_requested_mode(&self, provider_session_id: &str, record: RequestedModeRecord) {
        self.requested_modes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(provider_session_id.to_owned(), record);
    }

    pub(crate) fn record_created_mode(
        &self,
        provider_session_id: &str,
        report: &PermissionModeReport,
    ) {
        self.record_requested_mode(
            provider_session_id,
            RequestedModeRecord::from_report(report),
        );
    }

    /// Keeps a restored session's mode report when its record named the mode
    /// its create asked for; a session recorded before that was kept keeps
    /// whatever this Host already holds.
    #[cfg(any(test, feature = "test-support"))]
    pub fn record_restored_mode(&self, provider_session_id: &str, report: &PermissionModeReport) {
        if report.requested.is_some() {
            self.record_created_mode(provider_session_id, report);
        }
    }

    pub fn requested_mode(&self, provider_session_id: &str) -> RequestedModeRecord {
        self.requested_modes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(provider_session_id)
            .cloned()
            .unwrap_or_default()
    }
}

/// A session's setup, rebuilt as its create built it: in auto, the binding's
/// configured roots and the roots its creator named; in a named mode, only
/// its own folders. A record without a requested mode (written before these
/// were kept) rebuilds nothing.
pub(crate) fn restore_setup(
    configured: &ProviderWorkRoots,
    cwd: PathBuf,
    resume: &ProviderSessionResumeInputs,
) -> OpenSetup {
    let Some(requested_mode) = resume.requested_mode.as_deref() else {
        return OpenSetup {
            cwd,
            work_roots: SessionWorkRoots::default(),
            scratch_folder: None,
            mcp_session_auth: None,
        };
    };
    let auto = requested_mode == AUTO_PERMISSION_MODE;
    let scratch_folder = resume
        .scratch_folder
        .clone()
        .map(|folder| PathBuf::from(String::from(folder)));
    let configured = if auto {
        configured.clone()
    } else {
        ProviderWorkRoots::default()
    };
    let named: Vec<PathBuf> = if auto {
        resume
            .work_roots
            .iter()
            .flatten()
            .map(|root| PathBuf::from(String::from(root.clone())))
            .collect()
    } else {
        Vec::new()
    };
    let work_roots = session_work_roots(&configured, &cwd, &named, auto);
    OpenSetup {
        cwd,
        scratch_folder,
        work_roots,
        mcp_session_auth: None,
    }
}

pub(crate) fn session_work_roots(
    configured: &ProviderWorkRoots,
    cwd: &Path,
    named: &[PathBuf],
    router_auto: bool,
) -> SessionWorkRoots {
    if !router_auto {
        return SessionWorkRoots::default();
    }
    let roots = session_work_roots::session_work_roots(&configured.roots, cwd, named);
    SessionWorkRoots { roots, router_auto }
}

pub(crate) fn restore_mode(
    safe: Option<&std::collections::BTreeSet<String>>,
    mode: provider_session_machines::session_owner::RestoredMode,
    current: Option<String>,
) -> provider_session_machines::session_owner::RestoredMode {
    use provider_session_machines::{
        session_owner::RestoredMode, session_setting_machine::SettingValueId,
    };
    match (safe, mode) {
        (Some(allowed), RestoredMode::Reapply { value, .. })
            if value.0 != "auto" && !allowed.contains(&value.0) =>
        {
            RestoredMode::NotInSafeModes {
                current: current.map(SettingValueId),
            }
        }
        (_, other) => other,
    }
}

#[cfg(test)]
#[path = "provider_session_setup_test.rs"]
mod tests;
