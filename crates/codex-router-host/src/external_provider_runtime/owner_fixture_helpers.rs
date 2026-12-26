//! Helper operations on `RuntimeFixture` and `ExternalProviderRuntime` cancel/wait helpers.

use std::{path::PathBuf, sync::Arc};

use collaboration_protocol::{
    ConversationBindingIdentity, OperationId, ProviderIdentity, ProviderOperationKind,
    ProviderRequestedPolicy, RouterAccess, SessionId, SessionRef,
};
use provider_session_machines::{
    session_owner::SessionOwnerCommand, session_turn_machine::SessionTurn,
};
use switchboard_session_store_contracts::{
    ProviderOperationAdmission, ProviderSessionRecord, ProviderSessionResumeInputs,
};
use uuid::Uuid;

use super::{RuntimeFixture, fixture_error};
use crate::{
    ExternalProviderRuntime, ExternalProviderRuntimeError, session_owner_door::SessionOwnerAddress,
};

impl RuntimeFixture {
    pub(super) fn target(
        &self,
        provider_id: String,
    ) -> Result<SessionRef, ExternalProviderRuntimeError> {
        let session_id = SessionId::try_from(provider_id)
            .map_err(|_| ExternalProviderRuntimeError::LocalNotFound)?;
        Ok(SessionRef {
            endpoint: self.binding.endpoint.clone(),
            session_id,
        })
    }

    pub(super) fn owner(
        &self,
        target: &SessionRef,
    ) -> Result<Arc<SessionOwnerAddress>, ExternalProviderRuntimeError> {
        self.door
            .open(
                target.clone(),
                crate::provider_session_setup::session_work_roots::ProviderWorkRoots::default(),
            )
            .map_err(fixture_error)
    }

    pub(super) async fn admit(
        &self,
        operation: OperationId,
        kind: ProviderOperationKind,
        target: Option<&SessionRef>,
    ) -> Result<Uuid, ExternalProviderRuntimeError> {
        let correlation = Uuid::parse_str(operation.as_str()).map_err(fixture_error)?;
        let mut store = self.store.lock().await;
        store
            .admit(ProviderOperationAdmission {
                operation_id: operation.clone(),
                operation_kind: kind,
                binding: ConversationBindingIdentity::ExternalProvider {
                    binding: self.binding.clone(),
                },
                admitted_at_ms: 0,
            })
            .await
            .map_err(fixture_error)?;
        if let Some(target) = target {
            store
                .record_target(&operation, target, 0)
                .await
                .map_err(fixture_error)?;
        }
        if kind == ProviderOperationKind::ConversationCreate || kind.is_restore() {
            store
                .mark_may_have_dispatched(&operation, 0)
                .await
                .map_err(fixture_error)?;
        }
        Ok(correlation)
    }

    pub(super) fn record(
        target: SessionRef,
        cwd: PathBuf,
    ) -> Result<ProviderSessionRecord, ExternalProviderRuntimeError> {
        let actor = ProviderIdentity::from(target.clone());
        Ok(ProviderSessionRecord {
            account_profile_id: None,
            desired_state: Default::default(),
            antigravity_account_id: None,
            target,
            working_directory: cwd
                .display()
                .to_string()
                .try_into()
                .map_err(fixture_error)?,
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: actor.clone(),
            approver: actor,
            updated_at_ms: 0,
            resume: ProviderSessionResumeInputs::default(),
        })
    }
}

impl ExternalProviderRuntime {
    pub async fn cancel_active_prompt(
        &self,
        provider_id: String,
    ) -> Result<(), ExternalProviderRuntimeError> {
        self.cancel_fixture_prompt(provider_id, None).await
    }

    pub(crate) async fn cancel_prompt_operation(
        &self,
        provider_id: String,
        operation: OperationId,
    ) -> Result<(), ExternalProviderRuntimeError> {
        let operation = Uuid::parse_str(operation.as_str()).map_err(fixture_error)?;
        self.cancel_fixture_prompt(provider_id, Some(operation))
            .await
    }

    async fn cancel_fixture_prompt(
        &self,
        provider_id: String,
        operation: Option<Uuid>,
    ) -> Result<(), ExternalProviderRuntimeError> {
        let fixture = self.fixture().await?;
        let target = fixture.target(provider_id)?;
        let owner = fixture.owner(&target)?;
        let foreground = owner
            .snapshots()
            .borrow()
            .foreground
            .as_ref()
            .filter(|active| operation.is_none_or(|id| id == active.operation))
            .cloned()
            .ok_or_else(|| {
                ExternalProviderRuntimeError::Operation("prompt is no longer active".into())
            })?;
        owner
            .admit(SessionOwnerCommand::CancelTurn {
                generation: foreground.generation,
                turn: foreground.turn,
            })
            .await
            .map_err(fixture_error)
    }

    pub(crate) async fn wait_session_idle(
        &self,
        provider_id: String,
    ) -> Result<(), ExternalProviderRuntimeError> {
        let fixture = self.fixture().await?;
        let owner = fixture.owner(&fixture.target(provider_id)?)?;
        owner
            .snapshots()
            .wait_for(|snapshot| snapshot.turn == SessionTurn::Idle)
            .await
            .map_err(fixture_error)?;
        Ok(())
    }
}
