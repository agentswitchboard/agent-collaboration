use super::{OwnerRejection, OwnerResult, OwnerTransition, publication_effects::LOCAL_BUDGET};
use crate::SessionGeneration;
use crate::queued_entry_machine::{QueuedEntryEffect, SentOutcome};
use crate::session_cell_machine::{QueuedOperation, SessionCellEffect, SessionCellEvent};
use crate::session_owner::{
    AuthorizedWork, DeliveryPlacementKind, DispatchHolder, EffectInProgress, OwnerEffect,
    RevokeReason, TurnMembership,
};
use crate::session_owner::{
    EffectOutcome, InputWait, LastLiveTurn, OwnerInput, PendingPrompt, PromptAdmission,
    PromptCompletion, RemoteEffect, RouteRetirement, SessionDeadline, SessionOwnerEffect,
    SessionOwnerRefusal, SessionOwnerReply, SessionPublication, SessionStoreRequest, SteerOrigin,
    TurnDispatchMark, UndoProgress, WireOutcome,
};
use crate::session_turn_machine::{SessionTurn, TurnId};
use session_event_model::{InputId, TurnLostReason, TurnOutcome};

const MAX_WAITING_PROMPTS: usize = 128;

impl OwnerTransition {
    pub(super) fn admit_selected_prompt(
        &mut self,
        input: OwnerInput,
        admission: PromptAdmission,
        selected: Vec<session_event_model::SelectedSkill>,
    ) -> OwnerResult {
        if !selected.is_empty()
            && self.is_live(input.generation)
            && (!selected
                .iter()
                .all(|skill| self.next.ports.projection.skills.contains_selection(skill))
                || matches!(
                    admission,
                    PromptAdmission::Auto { .. }
                        | PromptAdmission::DeliveryAuto {
                            steering_supported: true
                        }
                ) && self.next.turn() != SessionTurn::Idle)
        {
            return Err(SessionOwnerRefusal::SkillSelectionChanged.into());
        }
        self.next
            .ports
            .selected_skills
            .insert(input.input.clone(), selected);
        self.admit_prompt(input, admission)
    }

    pub(super) fn admit_prompt(
        &mut self,
        input: OwnerInput,
        admission: PromptAdmission,
    ) -> OwnerResult {
        if admission == PromptAdmission::DirectWhenIdle {
            return self.admit_idle_prompt(input);
        }
        self.admit_prompt_on_run(input, admission, false)
    }

    fn admit_prompt_on_run(
        &mut self,
        input: OwnerInput,
        admission: PromptAdmission,
        replacement: bool,
    ) -> OwnerResult {
        if self.next.cell.run_generation() != Some(input.generation) {
            return Err(SessionOwnerRefusal::GenerationChanged.into());
        }
        if self.next.cell.settings_held() {
            return Err(SessionOwnerRefusal::SettingsUnresolved.into());
        }
        if let SessionTurn::Running { turn } = self.next.turn() {
            match admission {
                PromptAdmission::Auto { steering_supported } => {
                    return self.admit_existing_steer(
                        OwnerInput { turn, ..input },
                        steering_supported,
                        SteerOrigin::Auto,
                    );
                }
                PromptAdmission::DeliveryAuto {
                    steering_supported: true,
                } => {
                    return self.admit_existing_steer(
                        OwnerInput { turn, ..input },
                        true,
                        SteerOrigin::Auto,
                    );
                }
                _ => {}
            }
        }
        // The one exception: `Direct` waits for a setting change, when nothing else comes first.
        // That takes seconds and always ends, by the deadlines of the change. A refusal would be
        // worse for who changes the model and sends: the list of the command service would stop.
        let waits_for_a_setting_only = admission == PromptAdmission::Direct
            && self.next.prompts.is_empty()
            && self.line_blocker() == Some(EffectInProgress::SettingChange);
        if admission == PromptAdmission::Direct
            && !waits_for_a_setting_only
            && self.is_live(input.generation)
            && let Some(blocker) = self.new_prompt_blocker()
        {
            return Err(SessionOwnerRefusal::EffectInProgress(blocker).into());
        }
        // Otherwise it starts at once or it waits, and whoever waits is told so.
        let starts_at_once = self.line_can_start(input.generation) && self.next.prompts.is_empty();
        let queued =
            admission == PromptAdmission::Queue || !(starts_at_once || waits_for_a_setting_only);
        if queued
            && self
                .next
                .prompts
                .values()
                .filter(|pending| pending.wait != InputWait::Wire)
                .count()
                >= MAX_WAITING_PROMPTS
        {
            return Err(SessionOwnerRefusal::QueueFull.into());
        }
        if !replacement {
            self.require_new_input(&input.input)?;
        }
        if let Some(restore) = self.next.restore {
            self.depend_on_restore(input.operation, restore.run())?;
        }
        let operation = QueuedOperation(input.input.as_str().to_owned());
        let effects = self.cell_move(SessionCellEvent::Enqueue { operation })?;
        let Some(sequence) = effects.into_iter().find_map(|effect| match effect {
            SessionCellEffect::Queued { sequence, .. } => Some(sequence),
            _ => None,
        }) else {
            return Err(OwnerRejection::IgnoredLate);
        };
        self.next.ports.admitted_inputs.insert(input.input.clone());
        if queued && !self.await_delivery_evidence(&input, DeliveryPlacementKind::Queue) {
            self.effects.push(OwnerEffect::InputQueued(input.clone()));
        }
        self.next.prompts.insert(
            sequence,
            PendingPrompt {
                undo: UndoProgress::Asked,
                input,
                wait: InputWait::Admission,
                queued,
                parked_mark: None,
                recording: None,
                choose_steer_if_a_turn_starts: matches!(
                    admission,
                    PromptAdmission::Auto {
                        steering_supported: true
                    }
                ),
            },
        );
        self.drive_prompt_line()
    }

    pub(super) fn require_new_input(&self, input: &InputId) -> OwnerResult {
        let known = self
            .next
            .prompts
            .values()
            .map(|pending| &pending.input.input)
            .chain(self.next.steer.iter().map(|pending| &pending.input.input))
            .any(|pending| pending == input);
        if known || self.next.ports.admitted_inputs.contains(input) {
            Err(SessionOwnerRefusal::InputAlreadyAdmitted.into())
        } else {
            Ok(())
        }
    }

    pub(super) fn steer_contending_auto_after_take(
        &mut self,
        foreground: &OwnerInput,
    ) -> OwnerResult {
        if self.next.steer.is_some() {
            return Ok(());
        }
        let Some((&sequence, waiting)) = self
            .next
            .prompts
            .iter()
            .find(|(_, pending)| pending.wait == InputWait::Admission)
        else {
            return Ok(());
        };
        if !waiting.choose_steer_if_a_turn_starts
            || waiting.input.generation != foreground.generation
            || self
                .next
                .ports
                .selected_skills
                .get(&waiting.input.input)
                .is_some_and(|items| !items.is_empty())
        {
            return Ok(());
        }
        // Auto was waiting for a placement. Its line entry has never reached
        // a mark, so withdraw it locally and keep the same operation and input.
        let input = OwnerInput {
            turn: foreground.turn,
            ..waiting.input.clone()
        };
        let operation = QueuedOperation(input.input.as_str().to_owned());
        let effects = self.cell_move(SessionCellEvent::CancelEntry { operation })?;
        if !matches!(effects.as_slice(), [SessionCellEffect::Entry { sequence: removed, effect: QueuedEntryEffect::SettleNotSent(_), .. }] if *removed == sequence)
        {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.next.prompts.remove(&sequence);
        self.next.ports.admitted_inputs.remove(&input.input);
        self.admit_existing_steer(input, true, SteerOrigin::Auto)
    }

    pub(super) fn selected_skills_current(&self, input: &InputId) -> bool {
        self.next
            .ports
            .selected_skills
            .get(input)
            .is_none_or(|selected| {
                selected
                    .iter()
                    .all(|skill| self.next.ports.projection.skills.contains_selection(skill))
            })
    }

    pub(super) fn admit_idle_prompt(&mut self, input: OwnerInput) -> OwnerResult {
        self.require_live(input.generation)?;
        if let Some(blocker) = self.new_prompt_blocker() {
            return Err(SessionOwnerRefusal::EffectInProgress(blocker).into());
        }
        self.admit_prompt(input, PromptAdmission::Direct)
    }

    /// Whether the line may start its first prompt now. The line is driven by this, and an
    /// admission asks the same, so that what waits and who is told cannot differ.
    pub(super) fn line_can_start(&self, generation: SessionGeneration) -> bool {
        self.next.ports.connection_alive
            && self.is_live(generation)
            && !self.next.cell.settings_held()
            && self.line_blocker().is_none()
    }

    fn line_blocker(&self) -> Option<EffectInProgress> {
        self.prompt_blocker().or_else(|| {
            self.next
                .setting
                .is_some()
                .then_some(EffectInProgress::SettingChange)
        })
    }

    /// What comes before a prompt that is admitted now: what holds the line, or a prompt in it.
    fn new_prompt_blocker(&self) -> Option<EffectInProgress> {
        self.line_blocker()
            .or_else(|| (!self.next.prompts.is_empty()).then_some(EffectInProgress::QueuedPrompts))
    }

    pub(super) fn prompt_in_progress(&self) -> bool {
        self.prompt_blocker().is_some()
    }

    fn prompt_blocker(&self) -> Option<EffectInProgress> {
        if self.next.turn() != SessionTurn::Idle || self.next.ports.unattributed_running {
            return Some(EffectInProgress::TurnInProgress);
        }
        self.next
            .prompts
            .values()
            .any(|pending| pending.wait != InputWait::Admission)
            .then_some(EffectInProgress::PromptDispatch)
    }

    pub(super) fn apply_entry_effects(&mut self, effects: Vec<SessionCellEffect>) -> OwnerResult {
        for effect in effects {
            if let SessionCellEffect::Entry {
                sequence, effect, ..
            } = effect
            {
                self.release_entry_effect(sequence, effect)?;
            }
        }
        Ok(())
    }

    fn release_entry_effect(&mut self, sequence: u64, effect: QueuedEntryEffect) -> OwnerResult {
        let Some(pending) = self.next.prompts.get(&sequence) else {
            return Err(OwnerRejection::IgnoredLate);
        };
        let input = pending.input.clone();
        match effect {
            QueuedEntryEffect::StartSend => Ok(()),
            QueuedEntryEffect::WriteMark => {
                self.release(SessionOwnerEffect::Store(if pending.queued {
                    SessionStoreRequest::MarkQueuedDispatch(input)
                } else {
                    SessionStoreRequest::MarkDispatch(TurnDispatchMark {
                        input,
                        budget: LOCAL_BUDGET,
                    })
                }));
                self.arm_prompt_deadline(sequence, InputWait::DispatchStore)
            }
            QueuedEntryEffect::SendRequest => {
                self.require_live(input.generation)?;
                let pending = self
                    .next
                    .prompts
                    .get_mut(&sequence)
                    .ok_or(OwnerRejection::IgnoredLate)?;
                pending.wait = InputWait::Enqueue;
                pending.recording = None;
                self.issue_authorization(AuthorizedWork::Prompt(input))
            }
            QueuedEntryEffect::Unmark => {
                self.release(SessionOwnerEffect::Store(
                    SessionStoreRequest::UndoDispatch(input),
                ));
                if let Some(pending) = self.next.prompts.get_mut(&sequence) {
                    pending.undo = UndoProgress::Asked;
                }
                self.arm_prompt_deadline(sequence, InputWait::UndoStore)
            }
            QueuedEntryEffect::SettleNotSent(_)
            | QueuedEntryEffect::OverlayNotSentOverDispatch(_) => {
                self.finish_entry(sequence, input, RemoteEffect::None);
                Ok(())
            }
            QueuedEntryEffect::ReadBackRow(_) => {
                // There was no authorization. Offer known-unsent terminal
                // settlement to the same lane, behind any accepted mark.
                self.finish_entry(sequence, input, RemoteEffect::None);
                Ok(())
            }
            QueuedEntryEffect::SettleSent(outcome) => {
                let remote = match outcome {
                    SentOutcome::Applied => RemoteEffect::Applied,
                    SentOutcome::Refused => RemoteEffect::None,
                    SentOutcome::Unknown => RemoteEffect::Unknown,
                };
                self.finish_entry(sequence, input, remote);
                Ok(())
            }
        }
    }

    fn arm_prompt_deadline(&mut self, sequence: u64, wait: InputWait) -> OwnerResult {
        let pending = self
            .next
            .prompts
            .get_mut(&sequence)
            .ok_or(OwnerRejection::IgnoredLate)?;
        pending.wait = wait;
        let input = pending.input.clone();
        self.release(SessionOwnerEffect::ArmDeadline(SessionDeadline::Prompt {
            input,
            wait,
        }));
        Ok(())
    }

    pub(super) fn prompt_sequence(&self, input: &OwnerInput, wait: InputWait) -> OwnerResult<u64> {
        self.next
            .prompts
            .iter()
            .find_map(|(sequence, pending)| {
                (&pending.input == input && pending.wait == wait).then_some(*sequence)
            })
            .ok_or(OwnerRejection::IgnoredLate)
    }

    pub(super) fn dispatch_marked(
        &mut self,
        input: &OwnerInput,
        outcome: EffectOutcome,
    ) -> OwnerResult {
        let sequence = self.prompt_sequence(input, InputWait::DispatchStore)?;
        if self.is_live(input.generation) && !self.selected_skills_current(&input.input) {
            let operation = QueuedOperation(input.input.as_str().to_owned());
            let withdrawn = self.cell_move(SessionCellEvent::CancelEntry { operation })?;
            self.apply_entry_effects(withdrawn)?;
            self.next
                .ports
                .unsent_prompts
                .insert(input.clone(), RevokeReason::SkillSelectionChanged);
        }
        let event = match outcome {
            EffectOutcome::Applied => SessionCellEvent::MarkCommitted {
                sequence,
                // This is the local owner's permission to hand off. Transport
                // failures come back as a stamped wire result.
                transport_open: self.is_live(input.generation),
                turn: input.turn,
            },
            EffectOutcome::Failed => SessionCellEvent::MarkFailed { sequence },
            EffectOutcome::Unknown => SessionCellEvent::MarkUncertain { sequence },
        };
        let effects = self.cell_move(event)?;
        self.apply_entry_effects(effects)?;
        self.drive_prompt_line()
    }

    pub(super) fn dispatch_unmarked(
        &mut self,
        input: &OwnerInput,
        outcome: EffectOutcome,
    ) -> OwnerResult {
        let pending_prompt = self.prompt_sequence(input, InputWait::UndoStore);
        if pending_prompt.is_err()
            && let Some(reason) = self.next.ports.unsent_prompts.remove(input)
        {
            self.next.ports.selected_skills.remove(&input.input);
            self.next.ports.delivery_evidence.remove(&input.input);
            if self.steer_is_pending(input, InputWait::UndoStore) {
                self.next.steer = None;
            }
            self.release(SessionOwnerEffect::Reply(SessionOwnerReply::InputUnsent {
                input: input.clone(),
                reason,
            }));
            return self.drive_prompt_line();
        }
        if self.steer_is_pending(input, InputWait::UndoStore) {
            self.next.steer = None;
            if let Some(replacement) = self.next.ports.steer_replacement.take()
                && outcome == EffectOutcome::Applied
                && self.is_live(replacement.generation)
            {
                return self.admit_prompt_on_run(replacement, PromptAdmission::Queue, true);
            }
            self.reply_input(input.clone(), RemoteEffect::None);
            return Ok(());
        }
        let sequence = pending_prompt?;
        let event = if outcome == EffectOutcome::Applied {
            SessionCellEvent::UnmarkCommitted { sequence }
        } else {
            SessionCellEvent::UnmarkFailed { sequence }
        };
        let effects = self.cell_move(event)?;
        self.apply_entry_effects(effects)?;
        self.drive_prompt_line()
    }

    pub(super) fn dispatch_blocked_by_live(
        &mut self,
        input: &OwnerInput,
        holder: DispatchHolder,
    ) -> OwnerResult {
        let sequence = self.prompt_sequence(input, InputWait::DispatchStore)?;
        if self
            .next
            .prompts
            .get(&sequence)
            .is_none_or(|prompt| prompt.queued)
        {
            return Err(OwnerRejection::IgnoredLate);
        }
        let reason = match holder {
            DispatchHolder::Send { operation } => RevokeReason::EarlierSendInFlight { operation },
            DispatchHolder::Close => RevokeReason::BeingClosed,
        };
        self.next.ports.unsent_prompts.insert(input.clone(), reason);
        self.dispatch_marked(input, EffectOutcome::Failed)
    }

    pub(super) fn dispatch_blocked_by_unknown(
        &mut self,
        input: &OwnerInput,
        operation: uuid::Uuid,
    ) -> OwnerResult {
        let reason = RevokeReason::EarlierOutcomeUnknown { operation };
        self.next.ports.unsent_prompts.insert(input.clone(), reason);
        if self.steer_is_pending(input, InputWait::DispatchStore) {
            return self.steer_marked(input, EffectOutcome::Failed);
        }
        let sequence = self.prompt_sequence(input, InputWait::DispatchStore)?;
        let effects = self.cell_move(SessionCellEvent::MarkFailed { sequence })?;
        self.apply_entry_effects(effects)?;
        self.retire_waiting_inputs(reason)
    }

    pub(super) fn cancel_operation(&mut self, operation: uuid::Uuid) -> OwnerResult {
        if let Some(pending) = self
            .next
            .prompts
            .values()
            .find(|pending| pending.input.operation == operation)
        {
            let input = pending.input.clone();
            return if pending.wait == InputWait::Wire {
                self.cancel_turn(input.generation, input.turn)
            } else {
                self.cancel_queued(input.generation, &input.input)
            };
        }
        if let Some(input) = self
            .next
            .ports
            .provider_started_turn
            .as_ref()
            .filter(|input| input.operation == operation)
        {
            return self.cancel_turn(input.generation, input.turn);
        }
        Err(SessionOwnerRefusal::CancelTargetInactive.into())
    }

    pub(super) fn cancel_queued(
        &mut self,
        generation: SessionGeneration,
        input: &InputId,
    ) -> OwnerResult {
        if self.next.cell.run_generation() != Some(generation)
            || !self.next.prompts.values().any(|pending| {
                pending.input.generation == generation && &pending.input.input == input
            })
        {
            return Err(SessionOwnerRefusal::GenerationChanged.into());
        }
        if self.revoke_input(generation, input, RevokeReason::Cancelled) {
            return Ok(());
        }
        if let Some(pending) =
            self.next.prompts.values().find(|pending| {
                pending.input.generation == generation && &pending.input.input == input
            })
        {
            self.next
                .ports
                .unsent_prompts
                .insert(pending.input.clone(), RevokeReason::QueueCancelled);
        }
        let operation = QueuedOperation(input.as_str().to_owned());
        let effects = self.cell_move(SessionCellEvent::CancelEntry { operation })?;
        self.apply_entry_effects(effects)?;
        self.drive_prompt_line()
    }

    pub(super) fn cancel_turn(
        &mut self,
        generation: SessionGeneration,
        turn: TurnId,
    ) -> OwnerResult {
        self.require_live(generation)?;
        if self.next.turn() != (SessionTurn::Running { turn }) {
            return Err(SessionOwnerRefusal::GenerationChanged.into());
        }
        let provisional = self
            .next
            .prompts
            .values()
            .find(|pending| pending.input.turn == turn && pending.wait == InputWait::Enqueue)
            .map(|pending| pending.input.input.clone());
        if let Some(input_id) = provisional
            && self.revoke_input(generation, &input_id, RevokeReason::Cancelled)
        {
            return Ok(());
        }
        self.issue_cancel(generation, turn)
    }

    pub(super) fn finish_prompt(
        &mut self,
        input: &OwnerInput,
        outcome: WireOutcome<PromptCompletion>,
    ) -> OwnerResult {
        if let Some(previous) = self.next.ports.previous_wire_prompts.get(input).cloned() {
            return self.finish_previous_prompt(input, previous, outcome);
        }
        self.prompt_sequence(input, InputWait::Wire)?;
        // A turn cannot go on in a session that the agent has lost: nothing is left to confirm.
        if self.cancel_unconfirmed_for(input) && !self.agent_lost_the_session() {
            return self.reconcile_cancelled_prompt(input, outcome);
        }
        self.finish_observed_prompt(input, outcome)
    }

    fn agent_lost_the_session(&self) -> bool {
        matches!(
            &self.completing_prompt,
            Some((_, Err(failure))) if failure.lost_the_open_session()
        )
    }

    pub(super) fn finish_observed_prompt(
        &mut self,
        input: &OwnerInput,
        outcome: WireOutcome<PromptCompletion>,
    ) -> OwnerResult {
        let agent_lost_the_session = self.agent_lost_the_session();
        let (outcome, observed) = match outcome {
            WireOutcome::Confirmed(completion) => {
                let observed = TurnOutcome::Ended {
                    stop_reason: completion.stop_reason.clone(),
                    local_cause: completion.local_cause.clone(),
                };
                self.completing_prompt = Some((input.input.clone(), Ok(completion)));
                (SentOutcome::Applied, observed)
            }
            WireOutcome::Refused => (
                SentOutcome::Refused,
                TurnOutcome::Lost {
                    reason: TurnLostReason::ProviderTurnFailed,
                },
            ),
            WireOutcome::Unknown => (
                SentOutcome::Unknown,
                TurnOutcome::Lost {
                    reason: if matches!(self.completing_prompt, Some((_, Err(_)))) {
                        TurnLostReason::ProviderTurnFailed
                    } else {
                        TurnLostReason::EndNotObservable
                    },
                },
            ),
        };
        self.finish_turn(
            input,
            outcome,
            Some(observed),
            self.is_live(input.generation),
        )?;
        self.continue_close()?;
        if agent_lost_the_session && self.is_live(input.generation) {
            // The connection goes on, so nothing else ends this run. The next message loads
            // the session again.
            return self.run_lost(input.generation, RouteRetirement::RunLost);
        }
        if outcome == SentOutcome::Unknown {
            self.retire_waiting_inputs(RevokeReason::EarlierOutcomeUnknown {
                operation: input.operation,
            })
        } else {
            self.drive_prompt_line()
        }
    }

    pub(super) fn retire_waiting_inputs(&mut self, reason: RevokeReason) -> OwnerResult {
        let queued: Vec<_> = self
            .next
            .prompts
            .values()
            .filter(|pending| pending.wait == InputWait::Admission)
            .map(|pending| pending.input.clone())
            .collect();
        for input in queued {
            let operation = QueuedOperation(input.input.as_str().to_owned());
            self.next.ports.unsent_prompts.insert(input, reason);
            let effects = self.cell_move(SessionCellEvent::CancelEntry { operation })?;
            self.apply_entry_effects(effects)?;
        }
        Ok(())
    }

    pub(super) fn tag_waiting_inputs(&mut self, run: SessionGeneration, reason: RevokeReason) {
        for pending in self.next.prompts.values() {
            if pending.input.generation == run && pending.wait == InputWait::Admission {
                self.next
                    .ports
                    .unsent_prompts
                    .insert(pending.input.clone(), reason);
            }
        }
    }

    pub(super) fn end_turn_locally(&mut self, turn: TurnId) -> OwnerResult {
        self.end_unobservable_turn(turn, TurnLostReason::ProviderRetired)
    }

    pub(super) fn end_unobservable_turn(
        &mut self,
        turn: TurnId,
        reason: TurnLostReason,
    ) -> OwnerResult {
        if let Some(input) = self
            .next
            .ports
            .provider_started_turn
            .clone()
            .filter(|input| input.turn == turn)
        {
            self.next.ports.provider_started_turn = None;
            return self.finish_turn(
                &input,
                SentOutcome::Unknown,
                Some(TurnOutcome::Lost { reason }),
                false,
            );
        }
        let input = self
            .next
            .prompts
            .values()
            .find(|pending| {
                pending.input.turn == turn
                    && matches!(pending.wait, InputWait::Wire | InputWait::Enqueue)
            })
            .map(|pending| pending.input.clone())
            .ok_or(OwnerRejection::IgnoredLate)?;
        self.abandon_taken_prompt(&input);
        let observed = self
            .prompt_sequence(&input, InputWait::Wire)
            .is_ok()
            .then_some(TurnOutcome::Lost { reason });
        self.finish_turn(&input, SentOutcome::Unknown, observed, false)
    }

    pub(super) fn finish_turn(
        &mut self,
        input: &OwnerInput,
        outcome: SentOutcome,
        observed: Option<TurnOutcome>,
        idle: bool,
    ) -> OwnerResult {
        let cancel_requested = self.next.turn() == (SessionTurn::Cancelling { turn: input.turn });
        let effects = self.cell_move(SessionCellEvent::TurnEnded {
            turn: input.turn,
            outcome,
        })?;
        self.retire_turn_tools(input.generation, input.turn);
        if let Some(observed) = observed {
            self.next.ports.last_live_turn = Some(LastLiveTurn {
                turn_usage: self
                    .completing_prompt
                    .as_ref()
                    .filter(|(id, _)| id == &input.input)
                    .and_then(|(_, result)| result.as_ref().ok()?.turn_usage.as_deref().copied()),
                operation: input.operation,
                generation: input.generation,
                turn: input.turn,
                input: input.input.clone(),
                outcome: observed.clone(),
                cancel_requested,
                observed_at_ms: self.observed_at_ms,
            });
            self.effects
                .push(OwnerEffect::CallbackMembership(TurnMembership::End {
                    run: input.generation,
                    turn: input.turn,
                }));
            self.release(SessionOwnerEffect::Publish(SessionPublication::TurnEnded {
                generation: input.generation,
                turn: input.turn,
                outcome: observed,
                idle,
            }));
            if idle
                && self.next.ports.unattributed_running
                && self.shows_unattributed_running_event()
            {
                self.publish_fact(self.activity_fact(input.generation));
            }
        }
        self.apply_entry_effects(effects)?;
        self.clear_cancel_confirmation(input);
        Ok(())
    }

    pub(super) fn prompt_deadline(&mut self, input: &OwnerInput, wait: InputWait) -> OwnerResult {
        self.prompt_sequence(input, wait)?;
        match wait {
            InputWait::Admission => self.cancel_queued(input.generation, &input.input),
            InputWait::DispatchStore => self.dispatch_marked(input, EffectOutcome::Unknown),
            InputWait::UndoStore => self.dispatch_unmarked(input, EffectOutcome::Unknown),
            InputWait::Enqueue | InputWait::Wire => Err(OwnerRejection::IgnoredLate),
        }
    }

    pub(super) fn finish_retired_store_work(
        &mut self,
        generation: SessionGeneration,
    ) -> OwnerResult {
        let retiring: Vec<_> = self
            .next
            .prompts
            .values()
            .filter(|pending| pending.input.generation == generation)
            .map(|pending| (pending.input.clone(), pending.wait))
            .collect();
        for (input, wait) in retiring {
            if !matches!(wait, InputWait::Enqueue | InputWait::Wire) {
                self.prompt_deadline(&input, wait)?;
            }
        }
        if let Some(pending) = self.next.steer.clone().filter(|pending| {
            pending.input.generation == generation && pending.wait == InputWait::Admission
        }) {
            self.reject_delivery_placement(
                pending.input,
                DeliveryPlacementKind::Steer,
                RevokeReason::RunReplaced,
            )?;
        }
        Ok(())
    }

    pub(super) fn unmark_prompt(
        &mut self,
        input: &OwnerInput,
        reason: RevokeReason,
    ) -> OwnerResult {
        let sequence = self
            .next
            .prompts
            .iter()
            .find_map(|(sequence, pending)| (&pending.input == input).then_some(*sequence))
            .ok_or(OwnerRejection::IgnoredLate)?;
        self.next.prompts.remove(&sequence);
        self.next.ports.unsent_prompts.insert(input.clone(), reason);
        self.release(SessionOwnerEffect::Store(
            SessionStoreRequest::UndoDispatch(input.clone()),
        ));
        self.arm(
            super::super::OwnerDeadline::UndoStore {
                input: input.clone(),
            },
            super::publication_effects::LOCAL_BUDGET,
        );
        Ok(())
    }

    pub(super) fn waiting_for_prompt_enqueue(&self, turn: TurnId) -> bool {
        self.next
            .prompts
            .values()
            .any(|pending| pending.wait == InputWait::Enqueue && pending.input.turn == turn)
    }

    fn finish_entry(&mut self, sequence: u64, input: OwnerInput, remote: RemoteEffect) {
        self.next.prompts.remove(&sequence);
        if !self.cancel_unconfirmed_for(&input)
            && !self.next.ports.previous_wire_prompts.contains_key(&input)
        {
            self.reply_input(input, remote);
        }
    }

    pub(super) fn reply_input(&mut self, input: OwnerInput, remote: RemoteEffect) {
        self.next.ports.selected_skills.remove(&input.input);
        self.next.ports.delivery_evidence.remove(&input.input);
        if remote == RemoteEffect::None
            && let Some(reason) = self.next.ports.unsent_prompts.remove(&input)
        {
            self.release(SessionOwnerEffect::Reply(SessionOwnerReply::InputUnsent {
                input,
                reason,
            }));
            return;
        }
        let reply = match self.completing_prompt.take_if(|(id, _)| id == &input.input) {
            Some((_, Ok(completion))) => SessionOwnerReply::PromptCompleted { input, completion },
            Some((_, Err(failure))) => SessionOwnerReply::PromptFailed {
                input,
                remote,
                failure,
            },
            None => SessionOwnerReply::InputFinished { input, remote },
        };
        self.release(SessionOwnerEffect::Reply(reply));
    }
}
