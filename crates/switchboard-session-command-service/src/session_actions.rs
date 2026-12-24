//! Rename and fork as commands (M21, R75, R76); rewind is refused in M4 (R77).
//!
//! Rename writes the title event, the title's one lasting owner, with the receipt, the claim
//! and the ending in one save before it answers, and calls no agent; its copy to Central's
//! list is published afterwards and retried until it matches, and a failed publish never fails
//! the rename. Fork asks the agent through the named port, gives the new session Router-made
//! ids in the same workspace and on the same Mac, and registers it with Central before it is
//! shown; an unknown fork is never retried on its own.

use switchboard_session_calls::{CommandEnding, ForkedSession};
use switchboard_session_log::{
    CommandEndOutcome, CommandEvent, CommandReceipt, ReceiptAction, SessionLogEventPayload,
    SessionLogKey, SessionLogSessionInput, validate_session_title,
};
use switchboard_session_payloads::{CommandRefusalCode, ItemId, Sha256Hex};

use crate::command_core::{Admitted, CommandCore, EffectCheck};
use crate::command_ports::{ForkOutcome, ForkedChild};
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
        let Ok(titles) = self.writer.unpublished_titles().await else {
            return;
        };
        for title in titles {
            self.publish_title(&title.session_key).await;
        }
    }

    pub(crate) async fn fork(
        &self,
        guard: tokio::sync::MutexGuard<'_, crate::command_core::OwnerState>,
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
        // The deadline includes restore under the owner lock, then the fork and receipt.
        router_clock::timeout(
            self.clock.as_ref(),
            std::time::Duration::from_secs(60),
            self.run_claimed_fork(guard, admitted, request_id, cut, claim_number, live),
        )
        .await
        .unwrap_or(CommandEnding::MayHaveHappened {
            event_number: claim_number,
        })
    }

    async fn run_claimed_fork(
        &self,
        guard: tokio::sync::MutexGuard<'_, crate::command_core::OwnerState>,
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
                return may_have_happened;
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
            if self.effect_allowed(&admitted.fence) != EffectCheck::Allowed {
                return self
                    .end_claimed_before_effect(
                        admitted,
                        request_id,
                        CommandRefusalCode::PermissionWithdrawn,
                    )
                    .await;
            }
        }
        drop(guard);
        let (child_session_id, accept) = match self
            .agent
            .fork_session(&admitted.person, &admitted.log_key, cut)
            .await
        {
            ForkOutcome::Forked {
                child_session_id,
                accept,
            } => (child_session_id, accept),
            ForkOutcome::Unsupported => {
                return self
                    .end_claimed_before_effect(
                        admitted,
                        request_id,
                        CommandRefusalCode::ForkUnsupported,
                    )
                    .await;
            }
            ForkOutcome::Lost => return may_have_happened,
        };
        self.step(CommandStep::ForkAnswered);
        // D44: the new session's log is the Router's own, under a key it makes.
        let child = match admitted.log_key.hub_session() {
            Some((service, endpoint, _)) => {
                SessionLogKey::for_hub_session(service, endpoint, child_session_id.as_str())
            }
            None => SessionLogKey::new(format!(
                "{}/fork/{}",
                admitted.log_key.as_str(),
                self.mint()
            )),
        };
        let Ok(child_head) = self
            .writer
            .ensure_session(&SessionLogSessionInput {
                session_key: child.clone(),
                agent_kind: None,
                agent_session_id: Some(child_session_id.as_str().to_owned()),
            })
            .await
        else {
            return may_have_happened;
        };
        let Ok(central_session_id) = self
            .central
            .register_forked_session(&ForkedChild {
                parent: admitted.log_key.clone(),
                child: child.clone(),
                child_session_id: child_session_id.clone(),
                workspace_id: admitted.head.workspace_id.clone(),
            })
            .await
        else {
            // Unknown, never retried on its own; the unregistered session is never shown.
            return may_have_happened;
        };
        self.step(CommandStep::ForkRegistered);
        if !matches!(
            self.writer
                .bind_registration(
                    &child,
                    &central_session_id,
                    admitted.head.workspace_id.as_ref(),
                )
                .await,
            Ok(true)
        ) {
            return may_have_happened;
        }
        let Ok(history_id) = child_head.history_id.as_str().parse() else {
            return may_have_happened;
        };
        let events = [
            SessionLogEventPayload::Forked {
                actor: admitted.person.clone(),
                child_session_key: child.as_str().to_owned(),
                child_history_id: child_head.history_id.as_str().to_owned(),
                child_session_id: child_session_id.as_str().to_owned(),
                central_session_id: central_session_id.as_str().to_owned(),
                cut_item_id: cut.cloned(),
            },
            command(CommandEvent::Ended {
                outcome: CommandEndOutcome::Done,
            }),
        ]
        .into_iter()
        .map(|payload| self.writer.new_command_event(request_id, payload))
        .collect();
        let Ok(receipt) = self
            .writer
            .submit_events(admitted.log_key.clone(), None, events)
        else {
            return may_have_happened;
        };
        // Enqueue and transfer run in the same poll. A deadline or a dropped
        // caller can now stop waiting, but only the writer decides ownership.
        let writer = self.writer.clone();
        let parent_key = admitted.log_key.clone();
        let request = request_id.to_owned();
        let confirmation = tokio::spawn(async move {
            use switchboard_session_events::SessionLogCommitFailure;
            match receipt.await {
                Ok(Ok(saved)) => {
                    let _ = accept.send(());
                    saved.events.last().map(|event| event.event_number)
                }
                Err(_) | Ok(Err(SessionLogCommitFailure::WriterStopped)) => {
                    // Restart will reconcile the log. Never end a possibly saved fork.
                    let _ = accept.send(());
                    None
                }
                Ok(Err(SessionLogCommitFailure::Refused(_))) => None,
                Ok(Err(SessionLogCommitFailure::NotSaved(_))) => {
                    // The writer may itself have failed to read back an uncertain commit.
                    match writer.request_events(&parent_key, &request).await {
                        Ok(events)
                            if events.iter().any(|row| {
                                matches!(row.record.payload, SessionLogEventPayload::Forked { .. })
                            }) =>
                        {
                            let _ = accept.send(());
                            events.last().map(|row| row.event_number)
                        }
                        Ok(_) => None,
                        Err(_) => {
                            let _ = accept.send(());
                            None
                        }
                    }
                }
            }
        });
        let Ok(Some(event_number)) = confirmation.await else {
            return may_have_happened;
        };
        CommandEnding::Forked {
            event_number,
            child: ForkedSession {
                session_id: child_session_id,
                central_session_id,
                history_id,
            },
        }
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
