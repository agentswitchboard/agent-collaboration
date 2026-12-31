use super::{
    AuthorizationStatus, CloseAttempt, CloseOutcome, ClosePhase, CloseRequest, LoadAttempt,
    ObservationCause, ObservedSetting, OwnerEffect, OwnerRejection, OwnerResult, OwnerTransition,
    PendingRestore, PreparationStage, RemoteEffect, RestoreDisposition, RestoreFailure,
    RestoreFailureStage, RestorePhase, RestoreResult, RestoreWait, RouteRetirement, RunAttempt,
    SessionCellEffect, SessionCellEvent, SessionDeadline, SessionGeneration, SessionLifecycle,
    SessionOwnerEffect, SessionOwnerRefusal, SessionOwnerReply, SessionPublication, SessionTurn,
    SessionTurnEffect, SessionWireRequest, SettingEvidence, TurnMembership, WireOutcome,
};

impl OwnerTransition {
    pub(in super::super) fn restore_deadline(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        wait: RestoreWait,
    ) -> OwnerResult {
        let Some(pending) = self.next.restore else {
            return Err(OwnerRejection::IgnoredLate);
        };
        if pending.run() != run || pending.wait() != wait {
            return Err(OwnerRejection::IgnoredLate);
        }
        match pending {
            PendingRestore::Setup { .. } => {
                self.fail_loading(run, RestoreFailureStage::Setup, RemoteEffect::None)
            }
            PendingRestore::Wire { .. } => {
                self.fail_loading(run, RestoreFailureStage::Wire, RemoteEffect::Unknown)
            }
            PendingRestore::Model { via, .. } => {
                self.restore_selection_timeout(run, via, crate::ProviderSettingKind::Model)
            }
            PendingRestore::Effort { via, .. } => {
                self.restore_selection_timeout(run, via, crate::ProviderSettingKind::Effort)
            }
            PendingRestore::Mode { via, .. } => {
                self.record_restore_mode(None, Some(ObservationCause::NoAnswer));
                self.after_restore_mode(run, via, false)
            }
            PendingRestore::FastOff { setting, via, .. } => self.finish_fast_off(
                run,
                setting,
                via,
                SettingEvidence {
                    value: ObservedSetting::Unknown,
                    cause: Some(ObservationCause::NoAnswer),
                },
            ),
            PendingRestore::Preparing { .. } | PendingRestore::Activating { .. } => self
                .fail_restore(
                    run,
                    RestoreFailure::LocalPrerequisite {
                        stage: PreparationStage::HostSetup,
                    },
                    RemoteEffect::Applied,
                ),
        }
    }

    pub(in super::super) fn restore_failed_on_wire(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        failure: RestoreFailure,
    ) -> OwnerResult {
        if !matches!(self.next.restore, Some(PendingRestore::Wire { run: pending, .. }) if pending == run)
        {
            return Err(OwnerRejection::IgnoredLate);
        }
        let remote = if failure == RestoreFailure::NotEnqueued
            || failure
                .coded_evidence()
                .is_some_and(|coded| coded.definitely_no_effect())
        {
            RemoteEffect::None
        } else {
            RemoteEffect::Unknown
        };
        self.fail_restore(run, failure, remote)
    }

    pub(in super::super) fn fail_restore(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        failure: RestoreFailure,
        remote: RemoteEffect,
    ) -> OwnerResult {
        let stage = match self.next.restore {
            Some(PendingRestore::Setup { .. }) => RestoreFailureStage::Setup,
            Some(PendingRestore::Wire { .. }) => RestoreFailureStage::Wire,
            _ => RestoreFailureStage::Preparation,
        };
        self.retire_loading(run, stage, remote, failure)
    }

    pub(in super::super) fn fail_loading(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        stage: RestoreFailureStage,
        remote: RemoteEffect,
    ) -> OwnerResult {
        let failure = match stage {
            RestoreFailureStage::Setup => RestoreFailure::LocalPrerequisite {
                stage: PreparationStage::SavedSetup,
            },
            RestoreFailureStage::Wire if remote == RemoteEffect::Unknown => {
                RestoreFailure::NoAnswer
            }
            RestoreFailureStage::Wire => RestoreFailure::Lost { reported: None },
            RestoreFailureStage::Preparation => RestoreFailure::LocalPrerequisite {
                stage: PreparationStage::HostSetup,
            },
            RestoreFailureStage::Closed => RestoreFailure::Closed,
        };
        self.retire_loading(run, stage, remote, failure)
    }

    pub(super) fn retire_loading(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        stage: RestoreFailureStage,
        remote: RemoteEffect,
        failure: RestoreFailure,
    ) -> OwnerResult {
        let event = if failure == RestoreFailure::NoAnswer {
            SessionCellEvent::LoadUnanswered {
                attempt: run.attempt,
            }
        } else {
            SessionCellEvent::LoadFailed {
                attempt: run.attempt,
            }
        };
        let effects = self.cell_move(event)?;
        self.next.restore = None;
        let cause = if failure == RestoreFailure::Disconnected {
            RouteRetirement::ConnectionLost
        } else {
            RouteRetirement::RestoreFailed
        };
        self.reply_restore_failed(run, stage, remote, failure);
        let reason = if stage == RestoreFailureStage::Closed {
            crate::session_owner::RevokeReason::QueueClosed
        } else {
            crate::session_owner::RevokeReason::RestoreDidNotActivate
        };
        self.tag_waiting_inputs(run.generation, reason);
        self.apply_entry_effects(effects)?;
        self.retire_generation(run.generation, cause)?;
        Ok(())
    }

    pub(super) fn reply_restore_failed(
        &mut self,
        run: RunAttempt<LoadAttempt>,
        stage: RestoreFailureStage,
        remote: RemoteEffect,
        failure: RestoreFailure,
    ) {
        self.clear_restore_settings();
        self.settle_restore(RestoreResult {
            attempt: run,
            phase: if stage == RestoreFailureStage::Setup || failure == RestoreFailure::NotEnqueued
            {
                RestorePhase::Preflight
            } else {
                RestorePhase::Attempted
            },
            disposition: RestoreDisposition::Retired { failure, remote },
            observed: self.next.ports.observed.clone(),
            replay: None,
        });
        self.next.ports.replay_completeness = None;
        self.next.ports.replay.clear();
        self.next.ports.setup = None;
    }

    pub(in super::super) fn start_close(&mut self, request: CloseRequest) -> OwnerResult {
        let run = request.run;
        if self.next.cell.run_generation() != Some(run.generation) {
            return Err(SessionOwnerRefusal::GenerationChanged.into());
        }
        let effects = self.cell_move(SessionCellEvent::CloseRequested {
            attempt: run.attempt,
        })?;
        if let Some(restore) = self.next.restore.take() {
            self.reply_restore_failed(
                restore.run(),
                RestoreFailureStage::Closed,
                restore.remote(),
                RestoreFailure::Closed,
            );
        }
        self.next.ports.close_support = Some((run, request.provider_supports_close));
        // Resolve questions and permissions now. Dispatch authorizations still
        // require the writer's acknowledgement before we can free the run.
        self.resolve_previous_turn_interactions(run.generation);
        self.tag_waiting_inputs(
            run.generation,
            crate::session_owner::RevokeReason::QueueClosed,
        );
        self.revoke_run(run.generation);
        self.release(SessionOwnerEffect::ArmDeadline(SessionDeadline::Close(run)));
        for effect in &effects {
            if let SessionCellEffect::Turn(SessionTurnEffect::WriteCancel { turn }) = effect
                && !self.waiting_for_prompt_enqueue(*turn)
            {
                self.issue_cancel(run.generation, *turn)?;
            }
        }
        self.apply_entry_effects(effects)?;
        self.continue_close()
    }

    pub(in super::super) fn continue_close(&mut self) -> OwnerResult {
        if !self.next.ports.connection_alive {
            return Ok(());
        }
        let Some((run, ClosePhase::Freeing)) = self.closing() else {
            return Ok(());
        };
        if self.next.ports.authorizations.iter().any(|(key, pending)| {
            key.run == run.generation && pending.status != AuthorizationStatus::Taken
        }) {
            return Ok(());
        }
        let Some((_, supported)) = self.next.ports.close_support.take() else {
            return Ok(());
        };
        if supported {
            self.release(SessionOwnerEffect::Wire(SessionWireRequest::Close(run)));
            Ok(())
        } else {
            self.complete_close(run, CloseOutcome::RouterOnly)
        }
    }

    pub(in super::super) fn closing(&self) -> Option<(RunAttempt<CloseAttempt>, ClosePhase)> {
        match self.next.lifecycle() {
            SessionLifecycle::Closing {
                generation,
                attempt,
                phase,
                ..
            } => Some((
                RunAttempt {
                    generation,
                    attempt,
                },
                phase,
            )),
            _ => None,
        }
    }

    pub(in super::super) fn close_on_wire(
        &mut self,
        run: RunAttempt<CloseAttempt>,
        outcome: WireOutcome<()>,
    ) -> OwnerResult {
        if self.closing() != Some((run, ClosePhase::Freeing)) {
            return Err(OwnerRejection::IgnoredLate);
        }
        match outcome {
            WireOutcome::Confirmed(()) => self.complete_close(run, CloseOutcome::Confirmed),
            WireOutcome::Unknown => self.complete_close(run, CloseOutcome::OutcomeUnknown),
            WireOutcome::Refused => {
                let effects = self.cell_move(SessionCellEvent::CloseFailed {
                    attempt: run.attempt,
                })?;
                self.apply_entry_effects(effects)?;
                if !self.is_live(run.generation) {
                    self.retire_generation(run.generation, RouteRetirement::Closed)?;
                    self.release(SessionOwnerEffect::Publish(SessionPublication::Unloaded(
                        run.generation,
                    )));
                }
                let outcome = if self.is_live(run.generation) {
                    self.effects.push(OwnerEffect::ReopenRoute(run));
                    CloseOutcome::RefusedLive
                } else {
                    CloseOutcome::RefusedLoading
                };
                self.reply_close_finished(run, outcome);
                self.drive_after_setting()
            }
        }
    }

    pub(in super::super) fn close_deadline(
        &mut self,
        run: RunAttempt<CloseAttempt>,
    ) -> OwnerResult {
        let Some((pending, phase)) = self.closing() else {
            return Err(OwnerRejection::IgnoredLate);
        };
        if pending != run {
            return Err(OwnerRejection::IgnoredLate);
        }
        let waiting_for_enqueue = self.next.ports.close_support.is_some();
        self.abandon_running_turn()?;
        let outcome = match phase {
            ClosePhase::EndingTurn => CloseOutcome::DrainExpired,
            ClosePhase::Freeing if waiting_for_enqueue => CloseOutcome::NotEnqueued,
            ClosePhase::Freeing => CloseOutcome::OutcomeUnknown,
        };
        self.complete_close(run, outcome)
    }

    pub(in super::super) fn close_not_sent(
        &mut self,
        run: RunAttempt<CloseAttempt>,
    ) -> OwnerResult {
        if self.closing() != Some((run, ClosePhase::Freeing))
            || self.next.ports.close_support.is_some()
        {
            return Err(OwnerRejection::IgnoredLate);
        }
        self.complete_close(run, CloseOutcome::NotEnqueued)
    }

    pub(in super::super) fn complete_close(
        &mut self,
        run: RunAttempt<CloseAttempt>,
        outcome: CloseOutcome,
    ) -> OwnerResult {
        self.next.ports.close_support = None;
        let effects = self.cell_move(SessionCellEvent::CloseDone {
            attempt: run.attempt,
        })?;
        self.apply_entry_effects(effects)?;
        self.retire_generation(run.generation, RouteRetirement::Closed)?;
        let fact = if matches!(outcome, CloseOutcome::Confirmed | CloseOutcome::RouterOnly) {
            SessionPublication::Closed(run.generation)
        } else {
            SessionPublication::Unloaded(run.generation)
        };
        self.release(SessionOwnerEffect::Publish(fact));
        self.reply_close_finished(run, outcome);
        Ok(())
    }

    pub(super) fn reply_close_finished(
        &mut self,
        run: RunAttempt<CloseAttempt>,
        outcome: CloseOutcome,
    ) {
        self.release(SessionOwnerEffect::Reply(
            SessionOwnerReply::CloseFinished { run, outcome },
        ));
    }

    pub(in super::super) fn abandon_running_turn(&mut self) -> OwnerResult {
        match self.next.turn() {
            SessionTurn::Idle => Ok(()),
            SessionTurn::Running { turn } | SessionTurn::Cancelling { turn } => {
                self.end_turn_locally(turn)
            }
        }
    }

    pub(in super::super) fn retire_generation(
        &mut self,
        generation: SessionGeneration,
        cause: RouteRetirement,
    ) -> OwnerResult {
        self.next.ports.unattributed_running = false;
        self.own_turn_lost();
        self.retire_previous_prompts(generation);
        self.finish_retired_store_work(generation)?;
        self.retire_queued_settings(generation);
        self.discontinue_setting()?;
        self.retire_run_tools(generation);
        self.effects
            .push(OwnerEffect::CallbackMembership(TurnMembership::Retire(
                generation,
            )));
        self.effects
            .push(OwnerEffect::RetireRoute(generation, cause));
        Ok(())
    }
}
