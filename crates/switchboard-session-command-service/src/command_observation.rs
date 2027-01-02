use crate::agent_output_correlation::{RecordedPlacement, steered_into};
use crate::command_core::OwnerState;
use crate::command_service::SessionCommandService;
use switchboard_session_log::SessionLogKey;
use switchboard_session_payloads::{Item, ItemOrder, TurnId};
use tokio_util::sync::CancellationToken;
impl SessionCommandService {
    /// Delay the command owner's observation of a real turn end without delaying
    /// the provider or the log writer. Releasing the guard lets the watch proceed.
    #[cfg(feature = "test-support")]
    pub async fn hold_command_owner_for_test(&self, session: &SessionLogKey) -> impl Drop + use<> {
        self.core.owner(session).lock_owned().await
    }

    /// The hub saw `turn_id` end in `session`: a stop it settles parks the queue (D37), an
    /// ordinary end runs the next waiting prompt (R66).
    pub async fn turn_ended(&self, session: &SessionLogKey, turn_id: &TurnId) {
        self.turn_ended_awaiting_settlement(session, turn_id).await;
    }

    pub(crate) async fn turn_ended_awaiting_settlement(
        &self,
        session: &SessionLogKey,
        turn_id: &TurnId,
    ) -> Option<TurnId> {
        Box::pin(self.complete_pending_switch(session, turn_id)).await;
        let owner = self.core.owner(session);
        let mut state = owner.lock().await;
        self.core.turn_ended(&mut state, session, turn_id).await
    }

    /// Runs the next waiting prompt if it may run now, as after recording caught up (D41).
    pub async fn dispatch_waiting(&self, session: &SessionLogKey) {
        self.dispatch_waiting_awaiting_settlement(session).await;
    }

    pub(crate) async fn dispatch_waiting_awaiting_settlement(
        &self,
        session: &SessionLogKey,
    ) -> Option<TurnId> {
        let owner = self.core.owner(session);
        let mut state = owner.lock().await;
        self.dispatch_waiting_locked(&mut state, session).await
    }

    pub(crate) async fn dispatch_waiting_locked(
        &self,
        state: &mut OwnerState,
        session: &SessionLogKey,
    ) -> Option<TurnId> {
        // A lagged watcher may have missed the fenced turn's end. Only a
        // snapshot naming a different turn (or idle) proves it has settled.
        if let Some(turn) = state.gate.stop_fence.clone() {
            if self
                .core
                .agent
                .live_state(session)
                .await
                .is_some_and(|live| live.running_turn() != Some(&turn))
            {
                return self.core.turn_ended(state, session, &turn).await;
            }
            return None;
        }
        self.core
            .dispatch_queue(state, session, crate::command_values::QueueTrigger::Next)
            .await
    }

    /// The agent's first output carrying `request_id` arrived (R62).
    pub async fn agent_output_seen(&self, session: &SessionLogKey, request_id: &str) {
        let owner = self.core.owner(session);
        let _state = owner.lock().await;
        self.core.output_seen(session, request_id).await;
    }

    /// The agent's own output was placed at `place` on `turn_id` (R62): every placed prompt
    /// it is the first answering output of is seen at the agent. Placement alone never is.
    pub async fn agent_output_placed(
        &self,
        session: &SessionLogKey,
        turn_id: &TurnId,
        place: ItemOrder,
    ) {
        for request_id in self
            .core
            .outputs
            .agent_output(session, turn_id, place.get())
        {
            self.agent_output_seen(session, &request_id).await;
        }
    }

    /// The hub's typed view of `session` was attached anew holding `view`, the first time in
    /// this Router run or after a reset (R62). Every prompt the log still reads as placed is
    /// awaited again, so one placed before a restart is seen at its first answering output
    /// after it, and every awaited steer is anchored to the view's new numbering. Call it
    /// before telling the owner any output the view holds. When the log cannot be read, only
    /// the prompts already awaited in this run are anchored again.
    pub async fn agent_output_attached(&self, session: &SessionLogKey, view: &[Item]) {
        let recorded = self
            .core
            .writer
            .placed_unseen_prompts(session)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|prompt| RecordedPlacement {
                steered: steered_into(&prompt.verb, &prompt.turn_id),
                request_id: prompt.request_id,
                turn: prompt.turn_id,
                user_item: prompt.user_item_id,
            })
            .collect();
        let places = view
            .iter()
            .map(|item| (item.id.clone(), item.order.get()))
            .collect::<Vec<_>>();
        self.core.outputs.view_attached(session, recorded, &places);
    }

    /// Publishes every title Central's list does not yet match (R75).
    pub async fn publish_pending_titles(&self) {
        self.core.publish_pending_titles().await;
    }

    /// Scan saved titles once on startup, then on a local rename or a new registration.
    pub async fn run_title_publisher(
        self,
        shutdown: CancellationToken,
        mut registrations: tokio::sync::watch::Receiver<()>,
    ) {
        loop {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                () = self.core.publish_pending_titles() => {}
            }
            tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                () = self.core.unpublished_title.notified() => {},
                Ok(()) = registrations.changed() => {}
            }
        }
    }

    /// Sweeps expired stages from every session on the injected clock until shutdown, so an
    /// abandoned stage's room and body are given back though nobody calls on it again
    /// (R60, M19).
    pub async fn run_stage_sweeper(self, shutdown: CancellationToken) {
        loop {
            self.core.sweep_expired_stages();
            tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                () = self.core.clock.sleep_for(self.core.limits.stage_sweep_interval) => {}
            }
        }
    }
}
