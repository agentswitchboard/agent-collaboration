//! Adapt repaired log keys, saved provider state and prompt admission for restart recovery.
use crate::{
    ExternalProviderSupervisor, LiveSessionOwnershipCheck,
    external_provider_supervisor::{PromptBusyPolicy, ProviderPromptContentsRequest},
    provider_acp_session_loading::{ProviderSessionLoadOutcome, ensure_provider_session_loaded},
};
use collaboration_contracts::LoadPolicy;
use collaboration_protocol::OperationId;
use collaboration_runtime::restart_interrupted_resumer::{
    self, InterruptedTurnCandidate, RestartCandidateState, RestartRecoveryPrompt, RestartResumePort,
};
use futures_util::future::BoxFuture;
use provider_session_machines::session_turn_machine::SessionTurn;
use session_event_model::{InputId, PromptContent, ProviderSubmission, ProviderTurnInput};
use std::sync::{Arc, Weak};
use switchboard_session_events::{RepairedTurn, SessionLogKey};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

mod evidence;
pub(crate) use evidence::restart_evidence;

struct HostRestartResumeAdapter {
    supervisor: Weak<ExternalProviderSupervisor>,
    store: Weak<Mutex<ProviderOperationStore>>,
    ownership: Arc<dyn LiveSessionOwnershipCheck>,
    evidence: evidence::RestartEvidence,
}

pub(crate) fn recovery_task(
    turns: &[RepairedTurn],
    supervisor: Weak<ExternalProviderSupervisor>,
    store: Weak<Mutex<ProviderOperationStore>>,
    ownership: Arc<dyn LiveSessionOwnershipCheck>,
    evidence: evidence::RestartEvidence,
    shutdown: CancellationToken,
) -> BoxFuture<'static, ()> {
    let candidates = turns
        .iter()
        .map(|turn| InterruptedTurnCandidate {
            session_key: turn.session.as_str().to_owned(),
            hub_session_id: turn.session.hub_session().map(|(_, _, id)| id.to_owned()),
            turn_id: turn.turn_id.as_str().to_owned(),
            agent_turn_id: turn.agent_turn_id.clone(),
            started_at_ms: turn.started_at_ms,
        })
        .collect();
    let adapter = HostRestartResumeAdapter {
        supervisor,
        store,
        ownership,
        evidence,
    };
    restart_interrupted_resumer::recovery_task(candidates, adapter, shutdown)
}

impl RestartResumePort for HostRestartResumeAdapter {
    fn inspect_candidate<'a>(
        &'a self,
        turn: &'a InterruptedTurnCandidate,
    ) -> BoxFuture<'a, Option<RestartCandidateState>> {
        Box::pin(async move {
            let store = self.store.upgrade()?;
            let key = SessionLogKey::new(turn.session_key.clone());
            let (record, last_warm_input_id) = {
                let mut guard = store.lock().await;
                let target = if turn.hub_session_id.is_some() {
                    crate::session_command_adapter::provider_session(&key)?
                } else {
                    let id = workspace_ids::SessionId::try_from(turn.session_key.clone()).ok()?;
                    guard.session_target(&id).await.ok()??
                };
                let record = guard.session_record(&target).await.ok()??;
                let last_warm_input_id = guard
                    .last_warm_input_id(&record.target)
                    .await
                    .ok()
                    .flatten();
                (record, last_warm_input_id)
            };
            let is_warm_turn = turn
                .agent_turn_id
                .as_deref()
                .zip(last_warm_input_id.as_deref())
                .is_some_and(|(turn_input, warm_input)| turn_input == warm_input);
            let snapshot = self
                .supervisor
                .upgrade()?
                .owner_session_snapshot(&record.target);
            Some(RestartCandidateState {
                is_idle: snapshot.is_none_or(|snapshot| snapshot.turn == SessionTurn::Idle),
                active_scheduled_run: self
                    .evidence
                    .scheduled
                    .contains(&String::from(record.target.session_id.clone())),
                target: record.target,
                desired_state: record.desired_state,
                created_by: record.created_by,
                approver: record.approver,
                is_warm_turn,
            })
        })
    }

    fn load_and_prompt_recovery(&self, request: RestartRecoveryPrompt) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let (Some(supervisor), Some(store)) = (self.supervisor.upgrade(), self.store.upgrade())
            else {
                return false;
            };
            let outcome = ensure_provider_session_loaded(
                &supervisor,
                &store,
                self.ownership.as_ref(),
                &request.target,
                LoadPolicy::MayLoad,
            )
            .await;
            if !matches!(
                outcome,
                ProviderSessionLoadOutcome::Ready | ProviderSessionLoadOutcome::AlreadyLoaded
            ) {
                return false;
            }
            drop(store);
            let Ok(content) = PromptContent::text(request.text.to_owned()) else {
                return false;
            };
            supervisor
                .prompt_contents(ProviderPromptContentsRequest {
                    operation_id: OperationId::generate(),
                    input_id: InputId::generate(),
                    target: request.target,
                    requested_by: request.requested_by,
                    approver: request.approver,
                    input: ProviderTurnInput::Prompt(ProviderSubmission::plain(vec![content])),
                    busy: PromptBusyPolicy::RefuseBusy,
                })
                .await
                .is_ok()
        })
    }
}
