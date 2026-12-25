//! Rename and fork as commands (M21, R75, R76); rewind is refused in M4 (R77).
//!
//! Rename writes the title event, the title's one lasting owner, with the receipt, the claim
//! and the ending in one save before it answers, and calls no agent; its copy to Central's
//! list is published afterwards and retried until it matches, and a failed publish never fails
//! the rename. Fork asks the agent through the named port, gives the new session Router-made
//! ids in the same workspace and on the same Mac, and registers it with Central before it is
//! shown; an unknown fork is never retried on its own.

use switchboard_session_calls::CommandEnding;
use switchboard_session_log::{
    CommandEndOutcome, CommandEvent, CommandReceipt, ReceiptAction, SessionLogEventPayload,
    SessionLogKey, validate_session_title,
};
use switchboard_session_payloads::{CommandRefusalCode, ItemId, Sha256Hex};

use crate::command_core::{Admitted, CommandCore, EffectCheck};
use crate::command_ports::ForkOutcome;
use std::{sync::Arc, time::Duration};

// The gateway waits 65 s and the client 70 s. Only the caller's reply uses this budget.
const FORK_REPLY_WAIT: Duration = Duration::from_secs(60);
use crate::command_steps::CommandStep;
use crate::command_values::command;

impl CommandCore {
    pub(crate) async fn rename(
        &self,
        admitted: &Admitted,
        request_id: &str,
        digest: &Sha256Hex,
        title: &str,
    ) -> CommandEnding {
        let title = title.trim();
        if title.is_empty() {
            // An empty title would be made up automatically (R75).
            return self
                .refuse(admitted, request_id, digest, CommandRefusalCode::EmptyTitle)
                .await;
        }
        if validate_session_title(title).is_err() {
            // Central's list could never take it, so its publish would be retried for ever.
            return self
                .refuse(
                    admitted,
                    request_id,
                    digest,
                    CommandRefusalCode::ContentUnsupported,
                )
                .await;
        }
        // Check 2 (R70): a rename that waited behind another command is checked again.
        if let Some(refused) = self
            .refuse_unless_effect_allowed(admitted, request_id, digest)
            .await
        {
            return refused;
        }
        let receipt = CommandReceipt {
            sender: admitted.person.clone(),
            content_sha256: digest.clone(),
            action: ReceiptAction::Rename {
                title: title.to_owned(),
            },
        };
        let saved = self
            .save(
                &admitted.log_key,
                request_id,
                vec![
                    command(CommandEvent::Received { receipt }),
                    command(CommandEvent::Claimed {
                        turn_id: None,
                        admission_id: self.mint(),
                    }),
                    SessionLogEventPayload::TitleChanged {
                        title: title.to_owned(),
                    },
                    command(CommandEvent::Ended {
                        outcome: CommandEndOutcome::Done,
                    }),
                ],
            )
            .await;
        // D39: never shown as renamed before the title event is flushed.
        let Ok(numbers) = saved else {
            return crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind);
        };
        self.step(CommandStep::TitleFlushed);
        self.publish_title(&admitted.log_key).await;
        CommandEnding::Renamed {
            event_number: numbers.last().copied().unwrap_or_default(),
            title: title.to_owned(),
        }
    }

    /// Publishes the session's newest title to Central's list; a failure leaves it for the
    /// next retry (R75).
    pub(crate) async fn publish_title(&self, log_key: &SessionLogKey) {
        let Ok(Some(title)) = self.writer.latest_title(log_key).await else {
            return;
        };
        if !title.needs_publish() {
            return;
        }
        if self
            .central
            .publish_title(log_key, &title.title)
            .await
            .is_ok()
        {
            let _ = self
                .writer
                .mark_title_published(log_key, title.title_event_number)
                .await;
        }
    }

    /// Publishes every title Central's list does not yet match.
    pub(crate) async fn publish_pending_titles(&self) {
        let Ok(batch) = self.writer.unpublished_titles().await else {
            return;
        };
        let skipped = batch.skipped;
        let previous = std::mem::replace(
            &mut *self
                .last_skipped_titles
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            skipped,
        );
        if skipped != previous && skipped != Default::default() {
            tracing::warn!(
                invalid = skipped.invalid,
                unreadable = skipped.unreadable,
                "Skipped session titles during publication"
            );
        }
        for title in batch.titles {
            self.publish_title(&title.session_key).await;
        }
    }

    pub(crate) async fn fork(
        self: &Arc<Self>,
        guard: tokio::sync::OwnedMutexGuard<crate::command_core::OwnerState>,
        admitted: &Admitted,
        request_id: &str,
        digest: &Sha256Hex,
        cut: Option<&ItemId>,
    ) -> CommandEnding {
        let live = self.agent.live_state(&admitted.log_key).await;
        if live
            .as_ref()
            .is_none_or(|state| state.capabilities.is_some_and(|known| !known.fork))
        {
            return self
                .refuse(
                    admitted,
                    request_id,
                    digest,
                    CommandRefusalCode::ForkUnsupported,
                )
                .await;
        }
        // Check 2 (R70): a fork that waited behind another command is checked again.
        if let Some(refused) = self
            .refuse_unless_effect_allowed(admitted, request_id, digest)
            .await
        {
            return refused;
        }
        let receipt = CommandReceipt {
            sender: admitted.person.clone(),
            content_sha256: digest.clone(),
            action: ReceiptAction::Fork {
                cut_item_id: cut.cloned(),
            },
        };
        let Ok(claim) = self
            .save(
                &admitted.log_key,
                request_id,
                vec![
                    command(CommandEvent::Received { receipt }),
                    command(CommandEvent::Claimed {
                        turn_id: None,
                        admission_id: self.mint(),
                    }),
                ],
            )
            .await
        else {
            return crate::command_values::unrecorded(CommandRefusalCode::RecordingBehind);
        };
        self.step(CommandStep::ClaimFlushed);
        let claim_number = claim.last().copied().unwrap_or_default();
        // Check 2 (R70) once more right before the agent is asked: the claim's save may have
        // outlasted the sender's permission.
        if self.effect_allowed(&admitted.fence) != EffectCheck::Allowed {
            return self
                .end_claimed_before_effect(
                    admitted,
                    request_id,
                    CommandRefusalCode::PermissionWithdrawn,
                )
                .await;
        }
        let core = Arc::clone(self);
        let admitted = admitted.clone();
        let request_id = request_id.to_owned();
        let cut = cut.cloned();
        let task = self.fork_tasks.spawn(async move {
            tokio::select! {
                biased;
                () = core.fork_stop.cancelled() => CommandEnding::MayHaveHappened { event_number: claim_number },
                answer = core.run_claimed_fork(guard, &admitted, &request_id, cut.as_ref(), claim_number, live) => answer,
            }
        });
        // Dropping a JoinHandle only stops waiting. The tracker still owns the task.
        match router_clock::timeout(self.clock.as_ref(), FORK_REPLY_WAIT, task).await {
            Ok(Ok(answer)) => answer,
            _ => CommandEnding::MayHaveHappened {
                event_number: claim_number,
            },
        }
    }

    async fn run_claimed_fork(
        &self,
        guard: tokio::sync::OwnedMutexGuard<crate::command_core::OwnerState>,
        admitted: &Admitted,
        request_id: &str,
        cut: Option<&ItemId>,
        claim_number: u64,
        live: Option<crate::AgentLiveState>,
    ) -> CommandEnding {
        let may_have_happened = CommandEnding::MayHaveHappened {
            event_number: claim_number,
        };
        if live
            .as_ref()
            .is_some_and(|state| state.capabilities.is_none())
        {
            if let Some(reason) = self.restore_if_unloaded(admitted, live.as_ref()).await {
                return self
                    .end_claimed_before_effect(admitted, request_id, reason)
                    .await;
            }
            let restored = self.agent.live_state(&admitted.log_key).await;
            let Some(known) = restored.and_then(|state| state.capabilities) else {
                tracing::warn!(
                    request_id,
                    "fork capabilities unknown after restoring the parent"
                );
                return self
                    .end_claimed_before_effect(
                        admitted,
                        request_id,
                        CommandRefusalCode::HistoryNotRestored,
                    )
                    .await;
            };
            if !known.fork {
                return self
                    .end_claimed_before_effect(
                        admitted,
                        request_id,
                        CommandRefusalCode::ForkUnsupported,
                    )
                    .await;
            }
        }
        // Recheck across the task handoff even when the parent needed no restore.
        if self.effect_allowed(&admitted.fence) != EffectCheck::Allowed {
            return self
                .end_claimed_before_effect(
                    admitted,
                    request_id,
                    CommandRefusalCode::PermissionWithdrawn,
                )
                .await;
        }
        drop(guard);
        let child_session_id = match self
            .agent
            .fork_session(&admitted.person, &admitted.log_key, cut)
            .await
        {
            ForkOutcome::Forked { child_session_id } => child_session_id,
            ForkOutcome::Unsupported => {
                return self
                    .end_claimed_before_effect(
                        admitted,
                        request_id,
                        CommandRefusalCode::ForkUnsupported,
                    )
                    .await;
            }
            ForkOutcome::Refused(reason) => {
                return self
                    .end_claimed_before_effect(admitted, request_id, reason)
                    .await;
            }
            ForkOutcome::Lost => return may_have_happened,
        };
        self.step(CommandStep::ForkAnswered);
        self.save_registered_fork(admitted, request_id, child_session_id, cut)
            .await
            .unwrap_or(may_have_happened)
    }

    /// A claim that ends before any effect. Its ending is saved with
    /// `reason` and the refusal answered.
    pub(crate) async fn end_claimed_before_effect(
        &self,
        admitted: &Admitted,
        request_id: &str,
        reason: CommandRefusalCode,
    ) -> CommandEnding {
        let saved = self
            .save(
                &admitted.log_key,
                request_id,
                vec![command(CommandEvent::Ended {
                    outcome: CommandEndOutcome::FailedBeforeEffect { reason },
                })],
            )
            .await;
        CommandEnding::Refused {
            reason,
            next: crate::command_values::next_move(reason),
            event_number: saved.ok().and_then(|numbers| numbers.last().copied()),
            expected_sequence: None,
        }
    }
}
