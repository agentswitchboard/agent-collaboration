use super::super::HostResult;
use central_link_protocol::person_link_rpc::{
    JoinRequestDecision, PersonSessionApprovalOp, PersonSessionApprovalReply,
};
use collaboration_central_conformance::signin_fixtures as signed;
use collaboration_central_tokio::TokioWorkspaceHost;
use fleet_identity_protocol::OrganizationId;
use router_clock::RuntimeClock;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use switchboard_session_registration::{
    AdmittedSessionSummary, InteractiveAdmissionInput, InteractiveAdmissionOutcome,
    InteractiveSessionAdmissionService,
};
use tokio_util::sync::CancellationToken;

const RESULT_SUFFIX: &str = ".result.json";
const POLL_INTERVAL: Duration = Duration::from_millis(50);

const fn default_approve() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AdmitRequest {
    pub harness: String,
    pub session_id: String,
    #[serde(default = "default_approve")]
    pub approve: bool,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(super) enum AdmitResult {
    Admitted {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "centralSessionId")]
        central_session_id: String,
        #[serde(rename = "workspaceId")]
        workspace_id: String,
        harness: String,
        #[serde(rename = "endpointId")]
        endpoint_id: String,
        #[serde(rename = "alreadyAdmitted")]
        already_admitted: bool,
        #[serde(rename = "machineId")]
        machine_id: Option<String>,
        #[serde(rename = "approvalId")]
        approval_id: Option<String>,
    },
    PendingApproval {
        #[serde(rename = "approvalId")]
        approval_id: String,
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "workspaceId")]
        workspace_id: String,
        harness: String,
        #[serde(rename = "endpointId")]
        endpoint_id: String,
    },
    Error {
        message: String,
    },
}

pub(super) struct AdmitWatcherContext {
    pub admit_directory: PathBuf,
    pub workspace_id: String,
    pub organization: OrganizationId,
    pub host: Arc<TokioWorkspaceHost>,
    pub service: Arc<InteractiveSessionAdmissionService>,
    pub clock: Arc<dyn RuntimeClock>,
    pub stop: CancellationToken,
}

pub(super) fn spawn(context: AdmitWatcherContext) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let _ = Box::pin(process_pending_once(&context)).await;
            tokio::select! {
                () = context.stop.cancelled() => break,
                () = context.clock.sleep_for(POLL_INTERVAL) => {}
            }
        }
    })
}

pub(super) async fn process_pending_once(context: &AdmitWatcherContext) -> HostResult<usize> {
    let mut pending = Vec::new();
    for entry in fs::read_dir(&context.admit_directory)? {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') || name.ends_with(RESULT_SUFFIX) {
            continue;
        }
        let Some(stem) = name.strip_suffix(".json") else {
            continue;
        };
        if stem.is_empty() || !path.symlink_metadata()?.is_file() {
            continue;
        }
        let result_path = context
            .admit_directory
            .join(format!("{stem}{RESULT_SUFFIX}"));
        if result_path.try_exists()? {
            continue;
        }
        pending.push((name, path, result_path));
    }
    pending.sort_by(|left, right| left.0.cmp(&right.0));

    let mut processed = 0_usize;
    for (_name, request_path, result_path) in pending {
        if context.stop.is_cancelled() {
            break;
        }
        let outcome = match Box::pin(handle_request_file(context, &request_path)).await {
            Ok(result) => result,
            Err(error) => AdmitResult::Error {
                message: error.to_string(),
            },
        };
        write_result_atomic(&result_path, &outcome)?;
        processed += 1;
    }
    Ok(processed)
}

async fn handle_request_file(
    context: &AdmitWatcherContext,
    request_path: &Path,
) -> HostResult<AdmitResult> {
    let bytes = fs::read(request_path)?;
    let request: AdmitRequest = serde_json::from_slice(&bytes)?;
    let make_input = |approval_id| InteractiveAdmissionInput {
        session_id: request.session_id.clone(),
        workspace_id: context.workspace_id.clone(),
        harness: Some(request.harness.clone()),
        approval_id,
    };
    match context.service.admit(make_input(None)).await? {
        InteractiveAdmissionOutcome::Admitted(admitted) => Ok(admitted_result(
            AdmittedSessionSummary::from(admitted),
            None,
        )),
        InteractiveAdmissionOutcome::PendingApproval(pending) => {
            if !request.approve {
                return Ok(AdmitResult::PendingApproval {
                    approval_id: pending.approval_id.as_str().to_owned(),
                    session_id: String::from(pending.session.session_id),
                    workspace_id: pending.workspace_id.as_str().to_owned(),
                    harness: pending.harness.as_str().to_owned(),
                    endpoint_id: pending.harness.endpoint_id().to_owned(),
                });
            }
            let central = context.host.central(&context.organization).await?;
            let owner = signed::OWNER.parse()?;
            let caller = central.governance_caller(&owner, Vec::new(), true).await?;
            let id = pending.approval_id.as_str();
            let reply = central
                .execute_person_session_approval(
                    &caller,
                    PersonSessionApprovalOp::DecideSessionApproval {
                        operation_id: id.parse()?,
                        approval_id: id.parse()?,
                        decision: JoinRequestDecision::Approve,
                    },
                )
                .await?;
            if !matches!(reply, PersonSessionApprovalReply::Decided { .. }) {
                return Err("session approval refused".into());
            }
            let InteractiveAdmissionOutcome::Admitted(admitted) = context
                .service
                .admit(make_input(Some(id.to_owned())))
                .await?
            else {
                return Err("session still pending after fixture owner approval".into());
            };
            Ok(admitted_result(
                AdmittedSessionSummary::from(admitted),
                Some(id.to_owned()),
            ))
        }
    }
}

fn admitted_result(summary: AdmittedSessionSummary, approval_id: Option<String>) -> AdmitResult {
    AdmitResult::Admitted {
        session_id: summary.session_id,
        central_session_id: summary.central_session_id,
        workspace_id: summary.workspace_id,
        harness: summary.harness,
        endpoint_id: summary.endpoint_id,
        already_admitted: summary.already_admitted,
        machine_id: summary.machine_id,
        approval_id,
    }
}

fn write_result_atomic(path: &Path, result: &AdmitResult) -> HostResult<()> {
    let parent = path.parent().ok_or("missing result parent")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut temp, result)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)?;
    Ok(())
}

#[cfg(test)]
#[path = "admit_directory_watcher_test.rs"]
mod tests;
