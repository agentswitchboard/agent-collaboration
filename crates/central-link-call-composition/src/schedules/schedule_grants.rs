//! Each organization shares exactly one grant store between scheduled starts and session registration.
use crate::session_applying_adapters::FillSessionSecret;
use central_engine_model::EngineTime;
use central_link_protocol::schedule_rpc::StartFreshSessionRun;
use central_storage::StoreFailure;
use collaboration_central_core::{FreshLaunchFacts, PendingScheduleLaunch, ScheduleGrantIssuer};
use fleet_actor_identity::{
    CentralCreateGrantAuthority, DEFAULT_REMOTE_CREATE_GRANT_TTL_MS, GrantedSessionKind,
    ParentAttachmentFence, PendingCreateGrantBinding, PendingRemoteCreateGrants,
};
use fleet_identity_protocol::{
    HarnessKind, OrganizationId, RemoteSessionAccess, SessionCreateGrant, SessionStartExecution,
};
use std::sync::Arc;

#[derive(Clone)]
pub struct ScheduleGrants {
    organization: OrganizationId,
    pending: Arc<PendingRemoteCreateGrants>,
    fill: FillSessionSecret,
}
impl ScheduleGrants {
    pub fn new(organization: OrganizationId, fill: FillSessionSecret) -> Self {
        Self {
            organization,
            pending: Arc::new(PendingRemoteCreateGrants::new()),
            fill,
        }
    }
}
impl<T, A> crate::OrganizationLinkDispatcher<T, A> {
    #[must_use]
    pub fn with_schedule_grants(mut self, grants: &ScheduleGrants) -> Self {
        self.pending_create_grants = grants.pending.clone();
        self
    }
}
impl ScheduleGrantIssuer for ScheduleGrants {
    fn issue(
        &self,
        facts: FreshLaunchFacts,
        now: EngineTime,
    ) -> Result<PendingScheduleLaunch, StoreFailure> {
        let FreshLaunchFacts {
            parent,
            attachment,
            workspace,
            config,
            operation_id,
        } = facts;
        let agent_program = match config.endpoint_id.as_str() {
            "codex-local" => HarnessKind::Codex,
            "antigravity-local" => HarnessKind::Antigravity,
            "claude-local" => HarnessKind::Claude,
            "cursor-local" => HarnessKind::Cursor,
            _ => return Err(StoreFailure::Unavailable),
        };
        let enrollment: fleet_identity_protocol::EnrollmentId = attachment
            .enrollment_id
            .ok_or(StoreFailure::Unavailable)?
            .try_into()
            .map_err(|_| StoreFailure::Unavailable)?;
        let parent_attachment = ParentAttachmentFence {
            machine_id: attachment.target.machine_id.clone(),
            enrollment_id: enrollment.clone(),
            agent_session_id: attachment.target.session_id,
            attachment_generation: attachment
                .attachment_generation
                .ok_or(StoreFailure::Unavailable)?
                .try_into()
                .map_err(|_| StoreFailure::Unavailable)?,
        };
        let execution = SessionStartExecution::new(
            operation_id.as_str().to_owned(),
            "auto".to_owned(),
            RemoteSessionAccess::WorkspaceWrite,
        )
        .map_err(|_| StoreFailure::Unavailable)?;
        let expires_at = now
            .timestamp_millis()
            .checked_add(DEFAULT_REMOTE_CREATE_GRANT_TTL_MS)
            .and_then(EngineTime::from_timestamp_millis)
            .ok_or(StoreFailure::Unavailable)?;
        let mut bytes = zeroize::Zeroizing::new([0u8; 32]);
        (self.fill)(&mut bytes).map_err(|_| StoreFailure::Unavailable)?;
        let grant = SessionCreateGrant::from_bytes(&bytes);
        let guard = self.pending.register(
            &grant,
            PendingCreateGrantBinding {
                organization_id: self.organization.clone(),
                target_machine_id: attachment.target.machine_id,
                target_enrollment_id: enrollment.clone(),
                workspace_id: workspace.clone(),
                agent_program,
                execution,
                now,
                expires_at,
                authority: CentralCreateGrantAuthority::ParentSession {
                    parent_central_session_id: parent.clone(),
                    parent_attachment,
                    requested_kind: GrantedSessionKind::Delegate,
                },
            },
        );
        Ok(PendingScheduleLaunch {
            launch: Box::new(StartFreshSessionRun {
                endpoint_id: config.endpoint_id,
                working_directory: config.working_directory,
                model: config.model,
                effort: config.effort,
                workspace_id: workspace,
                parent_central_session_id: parent,
                create_grant: grant,
                launch_operation_id: operation_id,
                organization_id: self.organization.clone(),
                enrollment_id: enrollment,
            }),
            retain: Box::new(move || guard.retain_until_expiry()),
        })
    }
}
