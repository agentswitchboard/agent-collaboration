//! Resume interrupted work once per human session. The schedule driver and
//! delegate notifier own their respective recovery paths.
use collaboration_protocol::{ProviderIdentity, SessionRef};
use futures_util::future::BoxFuture;
use std::collections::BTreeMap;
use switchboard_session_store_contracts::SessionDesiredState;
use tokio_util::sync::CancellationToken;

const RECOVERY_PROMPT: &str = "The Router restarted while your previous turn was running. Check message_inbox and verify what already completed before re-running commands, then resume your interrupted work.";

pub struct InterruptedTurnCandidate {
    pub session_key: String,
    pub hub_session_id: Option<String>,
    pub turn_id: String,
    pub agent_turn_id: Option<String>,
    pub started_at_ms: i64,
}

pub struct RestartCandidateState {
    pub target: SessionRef,
    pub desired_state: SessionDesiredState,
    pub created_by: ProviderIdentity,
    pub approver: ProviderIdentity,
    pub is_idle: bool,
    pub active_scheduled_run: bool,
    pub is_warm_turn: bool,
}

pub struct RestartRecoveryPrompt {
    pub target: SessionRef,
    pub requested_by: ProviderIdentity,
    pub approver: ProviderIdentity,
    pub text: &'static str,
}

pub trait RestartResumePort: Send + Sync {
    fn inspect_candidate<'a>(
        &'a self,
        turn: &'a InterruptedTurnCandidate,
    ) -> BoxFuture<'a, Option<RestartCandidateState>>;
    fn load_and_prompt_recovery(&self, request: RestartRecoveryPrompt) -> BoxFuture<'_, bool>;
}

pub fn recovery_task(
    turns: Vec<InterruptedTurnCandidate>,
    port: impl RestartResumePort + 'static,
    shutdown: CancellationToken,
) -> BoxFuture<'static, ()> {
    Box::pin(async move {
        // Select before checking eligibility. Never fall back to older work when
        // the latest turn belongs to another recovery path.
        let mut newest = BTreeMap::new();
        for turn in &turns {
            let id = turn.hub_session_id.as_deref().unwrap_or(&turn.session_key);
            let entry = newest.entry(id).or_insert(turn);
            if turn.started_at_ms >= entry.started_at_ms {
                *entry = turn;
            }
        }
        for turn in newest.into_values() {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                () = resume_session(turn, &port) => {}
            }
        }
    })
}

async fn resume_session(turn: &InterruptedTurnCandidate, port: &dyn RestartResumePort) {
    let session = turn.session_key.as_str();
    let Some(state) = port.inspect_candidate(turn).await else {
        tracing::warn!(session, "cannot inspect interrupted session");
        return;
    };
    if state.desired_state != SessionDesiredState::Open
        || !matches!(state.created_by, ProviderIdentity::Human { .. })
        || !state.is_idle
        || state.active_scheduled_run
        || state.is_warm_turn
    {
        tracing::debug!(session, turn = %turn.turn_id, "skipping ineligible interrupted turn");
        return;
    }
    let request = RestartRecoveryPrompt {
        target: state.target,
        requested_by: state.created_by,
        approver: state.approver,
        text: RECOVERY_PROMPT,
    };
    if port.load_and_prompt_recovery(request).await {
        tracing::info!(event = "restart_interrupted_session_resumed", session);
    } else {
        tracing::debug!(session, "restart load or prompt refused");
    }
}

#[cfg(test)]
#[path = "restart_interrupted_resumer_test.rs"]
mod tests;
