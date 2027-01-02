//! An endpoint retains each requested mode across connection replacements.
//! Create and restore derive session folders from endpoint roots and the stored request.

pub mod session_work_roots;

use self::session_work_roots::ProviderWorkRoots;
use collaboration_protocol::RouterAccess;
use provider_session_machines::harness_lifecycle::{
    AUTO_PERMISSION_MODE, OpenSetup, PermissionModeReport, SessionWorkRoots,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use switchboard_harness_contracts::OpenAccess;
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

pub(crate) const fn open_access(access: RouterAccess) -> OpenAccess {
    match access {
        RouterAccess::WriteRestricted => OpenAccess::WriteRestricted,
        RouterAccess::WorkspaceWrite => OpenAccess::WorkspaceWrite,
    }
}

/// Only auto sessions inherit configured and named roots. Access and scratch
/// remain part of the launch even for records written before modes were saved.
pub(crate) fn restore_setup(
    configured: &ProviderWorkRoots,
    cwd: PathBuf,
    access: RouterAccess,
    resume: &ProviderSessionResumeInputs,
) -> OpenSetup {
    let auto = resume.requested_mode.as_deref() == Some(AUTO_PERMISSION_MODE);
    let scratch_folder = resume
        .scratch_folder
        .clone()
        .map(|folder| PathBuf::from(String::from(folder)));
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
    let work_roots = session_work_roots(configured, &cwd, &named, auto);
    OpenSetup {
        cwd,
        requested_access: Some(open_access(access)),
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

#[cfg(test)]
#[path = "provider_session_setup_test.rs"]
mod tests;
