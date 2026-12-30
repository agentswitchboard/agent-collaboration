//! Consume a Central-authorized child launch before entering the ordinary turn driver.
use crate::ProviderSessionRegistration;
use central_link_protocol::{
    schedule_rpc::{
        ScheduleRunOutcome as Outcome, StartFailureReason as Failure, StartFreshSessionRun,
        StartScheduleRun,
    },
    session_create_rpc::{
        CreateSessionTarget, ExecuteCreateSession, ExecuteCreateSessionReply, RemoteCreateCreator,
        RemoteSessionAccess,
    },
};
use collaboration_protocol::{EndpointRef, SessionRef, UuidIdentity};
use fleet_identity_protocol::HarnessKind;
use std::sync::{Arc, OnceLock};
use switchboard_message_system::{
    remote_create_port::RemoteCreateExecutionPort,
    schedule_run_port::{
        AcceptedAttemptRecovery, ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter,
    },
};
use switchboard_session_store_contracts::SavedSessionCommand;
use workspace_ids::SessionId;

pub struct ScheduledChildExecutor {
    pub prompt: Arc<dyn ScheduleRunExecutionPort>,
    pub create: Arc<dyn RemoteCreateExecutionPort>,
    pub registration: Arc<OnceLock<ProviderSessionRegistration>>,
    pub service: UuidIdentity,
}
impl ScheduledChildExecutor {
    async fn parent_directory(
        &self,
        start: &StartScheduleRun,
        fresh: &StartFreshSessionRun,
    ) -> Result<String, Failure> {
        let registrar = self.registration.get().ok_or(Failure::SessionGone)?;
        for endpoint in [
            "codex-local",
            "claude-local",
            "antigravity-local",
            "cursor-local",
        ] {
            let target = SessionRef {
                endpoint: EndpointRef {
                    service_id: self.service.clone(),
                    endpoint_id: endpoint
                        .to_owned()
                        .try_into()
                        .map_err(|_| Failure::InternalFault)?,
                },
                session_id: start
                    .session_id
                    .as_str()
                    .to_owned()
                    .try_into()
                    .map_err(|_| Failure::SessionGone)?,
            };
            if registrar
                .registered_central_session_id(&target)
                .await
                .map_err(|_| Failure::InternalFault)?
                .as_ref()
                != Some(&fresh.parent_central_session_id)
            {
                continue;
            }
            let record = registrar
                .store
                .lock()
                .await
                .session_record(&target)
                .await
                .map_err(|_| Failure::InternalFault)?
                .ok_or(Failure::SessionGone)?;
            record
                .desired_state
                .authorize(SavedSessionCommand::Schedule)
                .map_err(|_| Failure::SessionBlocked)?;
            return Ok(String::from(record.working_directory));
        }
        Err(Failure::SessionGone)
    }
    async fn launch(
        &self,
        start: &StartScheduleRun,
        fresh: StartFreshSessionRun,
    ) -> Result<SessionId, Failure> {
        let agent_program = match fresh.endpoint_id.as_str() {
            "codex-local" => HarnessKind::Codex,
            "claude-local" => HarnessKind::Claude,
            "antigravity-local" => HarnessKind::Antigravity,
            "cursor-local" => HarnessKind::Cursor,
            _ => return Err(Failure::SessionBlocked),
        };
        let working_directory = match &fresh.working_directory {
            Some(path) => path.clone(),
            None => self.parent_directory(start, &fresh).await?,
        };
        let target = CreateSessionTarget {
            organization_id: fresh.organization_id,
            machine_id: start.machine_id.clone(),
            enrollment_id: fresh.enrollment_id,
        };
        let request = ExecuteCreateSession {
            operation_id: fresh.launch_operation_id.as_str().to_owned(),
            grant: fresh.create_grant,
            workspace_id: fresh.workspace_id,
            agent_program,
            working_directory,
            access: RemoteSessionAccess::WorkspaceWrite,
            mode: "auto".into(),
            model: fresh.model,
            effort: fresh.effort,
            fast: None,
            work_roots: vec![],
            creator: RemoteCreateCreator::ParentSession {
                parent_central_session_id: fresh.parent_central_session_id,
            },
        };
        match self.create.execute_create_session(target, request).await {
            ExecuteCreateSessionReply::Created {
                session,
                provider_endpoint,
                ..
            } if session.machine_id == start.machine_id
                && session.session_id != start.session_id
                && provider_endpoint.endpoint_id == fresh.endpoint_id
                && provider_endpoint.service_id == String::from(self.service.clone()) =>
            {
                Ok(session.session_id)
            }
            ExecuteCreateSessionReply::Created { .. } => Err(Failure::InternalFault),
            ExecuteCreateSessionReply::Refused { .. } => Err(Failure::SessionBlocked),
        }
    }
}
impl ScheduleRunExecutionPort for ScheduledChildExecutor {
    fn recover_accepted_run<'a>(
        &'a self,
        attempt: AcceptedAttemptRecovery,
        reporter: &'a dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'a> {
        let Some(child) = attempt.run_session_id.clone() else {
            return self.prompt.recover_accepted_run(attempt, reporter);
        };
        Box::pin(async move {
            if attempt.session_id.as_deref() != Some(child.as_str()) {
                if let Ok(summary) = "Scheduled child recovery identity mismatch"
                    .to_owned()
                    .try_into()
                {
                    reporter
                        .report(Outcome::TurnFailed {
                            summary,
                            run_session_id: Some(child),
                        })
                        .await;
                }
                return;
            }
            self.prompt
                .recover_accepted_run(attempt, &ChildReporter { child, reporter })
                .await
        })
    }
    fn execute<'a>(
        &'a self,
        mut start: StartScheduleRun,
        reporter: &'a dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'a> {
        Box::pin(async move {
            let Some(fresh) = start.fresh_launch.take() else {
                return self.prompt.execute(start, reporter).await;
            };
            let child = match self.launch(&start, *fresh).await {
                Ok(child) => child,
                Err(reason) => return reporter.report(Outcome::StartFailed { reason }).await,
            };
            reporter.observe_child(child.as_str());
            start.session_id = child.clone();
            self.prompt
                .execute(start, &ChildReporter { child, reporter })
                .await;
        })
    }
}
struct ChildReporter<'a> {
    child: SessionId,
    reporter: &'a dyn ScheduleRunReporter,
}
impl ScheduleRunReporter for ChildReporter<'_> {
    fn mark_submission_started(&self) {
        self.reporter.mark_submission_started()
    }
    fn captures_summary(&self) -> bool {
        true
    }
    fn observe_target(&self, endpoint: String, turn: Option<String>) {
        self.reporter.observe_target(endpoint, turn)
    }
    fn report(&self, mut outcome: Outcome) -> ScheduleRunFuture<'_> {
        match &mut outcome {
            Outcome::TurnAccepted { run_session_id, .. }
            | Outcome::TurnFinished { run_session_id, .. }
            | Outcome::TurnFailed { run_session_id, .. } => {
                *run_session_id = Some(self.child.clone())
            }
            Outcome::StartFailed { .. } => {}
        }
        self.reporter.report(outcome)
    }
}

#[cfg(test)]
#[path = "scheduled_child_test.rs"]
mod tests;
