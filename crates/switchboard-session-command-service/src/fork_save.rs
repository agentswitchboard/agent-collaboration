//! Complete the local log of an already registered fork without repeating its effects.
use crate::{
    CommandStep, ForkedChild,
    command_core::{Admitted, CommandCore},
    command_values::command,
};
use std::time::Duration;
use switchboard_session_calls::{CommandEnding, ForkedSession};
use switchboard_session_events::{SessionLogCommitFailure, SessionLogEventRefusal};
use switchboard_session_log::{
    CommandEndOutcome, CommandEvent, NewSessionLogEvent, SessionLogEventPayload, SessionLogKey,
    SessionLogSessionInput,
};
use switchboard_session_payloads::ItemId;
use workspace_ids::SessionId;

struct ForkReceipt {
    child: ForkedSession,
    events: Vec<NewSessionLogEvent>,
    refused: Option<SessionLogEventRefusal>,
}

enum SaveFailure {
    Retry(String),
    Final(String),
    VerifyRefusal,
    WriterStopped,
}

impl CommandCore {
    pub(crate) async fn save_registered_fork(
        &self,
        admitted: &Admitted,
        request: &str,
        session_id: SessionId,
        cut: Option<&ItemId>,
    ) -> Option<CommandEnding> {
        let key = match admitted.log_key.hub_session() {
            Some((service, endpoint, _)) => {
                SessionLogKey::for_hub_session(service, endpoint, session_id.as_str())
            }
            None => SessionLogKey::new(format!(
                "{}/fork/{}",
                admitted.log_key.as_str(),
                self.mint()
            )),
        };
        let child = ForkedChild {
            parent: admitted.log_key.clone(),
            child: key,
            child_session_id: session_id,
            workspace_id: admitted.head.workspace_id.clone(),
        };
        let mut receipt = None;
        let mut delay = Duration::from_millis(100);
        let mut retrying = false;
        loop {
            match self
                .save_fork_once(&child, admitted, request, cut, &mut receipt)
                .await
            {
                Ok(event_number) => {
                    if retrying {
                        tracing::info!(request, "saved pending fork receipt");
                    }
                    return Some(CommandEnding::Forked {
                        event_number,
                        child: receipt?.child,
                    });
                }
                // Read back immediately. A read failure backs off without reissuing the write.
                Err(SaveFailure::VerifyRefusal) => continue,
                Err(SaveFailure::Final(cause)) => {
                    tracing::error!(request, %cause, "registered fork has no confirmed parent receipt");
                    return None;
                }
                Err(SaveFailure::WriterStopped) => {
                    tracing::warn!(request, "writer stopped before confirming the fork receipt");
                    return None;
                }
                Err(SaveFailure::Retry(cause)) => {
                    if !retrying {
                        tracing::warn!(request, %cause, "fork registered, retrying local log save");
                        retrying = true;
                    }
                    self.clock
                        .sleep_until(self.clock.monotonic_now().after(delay))
                        .await;
                    delay = (delay * 2).min(Duration::from_secs(60));
                }
            }
        }
    }

    async fn confirmed_fork(
        &self,
        parent: &SessionLogKey,
        request: &str,
        pending: &ForkReceipt,
    ) -> Result<Option<u64>, SaveFailure> {
        let saved = self
            .writer
            .request_events(parent, request)
            .await
            .map_err(|error| SaveFailure::Retry(format!("receipt read: {error}")))?;
        self.step(CommandStep::ForkReceiptChecked);
        // Both events commit as one group. Its final event ID proves this exact save.
        if let Some(last) = pending.events.last()
            && let Some(row) = saved.iter().find(|row| row.event_id == last.event_id)
        {
            return Ok(Some(row.event_number));
        }
        if let Some(reason) = pending.refused {
            return Err(SaveFailure::Final(reason.to_string()));
        }
        Ok(None)
    }

    async fn save_fork_once(
        &self,
        child: &ForkedChild,
        admitted: &Admitted,
        request: &str,
        cut: Option<&ItemId>,
        receipt: &mut Option<ForkReceipt>,
    ) -> Result<u64, SaveFailure> {
        // The writer may have committed both events and lost its confirmation.
        // Never submit again until the read succeeds, even after a failed readback.
        if let Some(pending) = receipt.as_ref()
            && let Some(number) = self.confirmed_fork(&child.parent, request, pending).await?
        {
            return Ok(number);
        }
        let head = self
            .writer
            .ensure_session(&SessionLogSessionInput {
                session_key: child.child.clone(),
                agent_kind: None,
                agent_session_id: Some(child.child_session_id.to_string()),
            })
            .await
            .map_err(|error| SaveFailure::Retry(format!("child log: {error}")))?;
        let central_session_id = self
            .central
            .fork_binding(child)
            .await
            .map_err(|_| SaveFailure::Retry("child binding unreadable".into()))?
            .ok_or_else(|| SaveFailure::Final("child binding ended or changed".into()))?;
        if head
            .central_session_id
            .as_ref()
            .is_some_and(|id| id != &central_session_id)
            || head.workspace_id.is_some() && head.workspace_id != child.workspace_id
        {
            return Err(SaveFailure::Final("child log binding changed".into()));
        }
        let history_id = head
            .history_id
            .as_str()
            .parse()
            .map_err(|_| SaveFailure::Final("invalid child history id".into()))?;
        let pending = receipt.get_or_insert_with(|| {
            self.step(CommandStep::ForkRegistered);
            let events = [
                SessionLogEventPayload::Forked {
                    actor: admitted.person.clone(),
                    child_session_key: child.child.as_str().to_owned(),
                    child_history_id: head.history_id.as_str().to_owned(),
                    child_session_id: child.child_session_id.to_string(),
                    central_session_id: central_session_id.to_string(),
                    cut_item_id: cut.cloned(),
                },
                command(CommandEvent::Ended {
                    outcome: CommandEndOutcome::Done,
                }),
            ]
            .into_iter()
            .map(|payload| self.writer.new_command_event(request, payload))
            .collect();
            ForkReceipt {
                child: ForkedSession {
                    session_id: child.child_session_id.clone(),
                    central_session_id: central_session_id.clone(),
                    history_id,
                },
                events,
                refused: None,
            }
        });
        if pending.child.central_session_id != central_session_id
            || pending.child.history_id.as_str() != head.history_id.as_str()
        {
            return Err(SaveFailure::Final("child log binding changed".into()));
        }
        if head.central_session_id.is_none()
            && !self
                .writer
                .bind_registration(
                    &child.child,
                    &central_session_id,
                    child.workspace_id.as_ref(),
                )
                .await
                .map_err(|error| SaveFailure::Retry(format!("binding save: {error}")))?
        {
            return Err(SaveFailure::Retry(
                "child log missing during binding".into(),
            ));
        }
        match self
            .writer
            .commit_events(child.parent.clone(), None, pending.events.clone())
            .await
        {
            Ok(saved) => saved
                .durable_end()
                .ok_or_else(|| SaveFailure::Retry("missing commit confirmation".into())),
            Err(SessionLogCommitFailure::WriterStopped) => Err(SaveFailure::WriterStopped),
            Err(SessionLogCommitFailure::Refused(reason)) => {
                pending.refused = Some(reason);
                Err(SaveFailure::VerifyRefusal)
            }
            Err(error @ SessionLogCommitFailure::NotSaved(_)) => {
                Err(SaveFailure::Retry(error.to_string()))
            }
        }
    }
}
