//! Caller-side proof, bounded transfers and one catch-up per replacement connection.
use crate::{
    CALL_BUDGET, ProviderSessionRegistration,
    remote_prompt_state::{digest, part_at},
};
use central_link_protocol::{
    SessionRequestProof,
    session_remote_ops_rpc::{
        ControlRemoteSession, ControlRemoteSessionReply, ControlRemoteSessionRpc,
        ExecutePromptSessionReply as Submission, ListWorkspaceSessions, ListWorkspaceSessionsRpc,
        PromptRemoteSession, PromptRemoteSessionRpc, REMOTE_PROMPT_PART_MAX_BYTES,
        ReadPromptPartReply, ReadRemotePromptPart, ReadRemotePromptPartRpc,
        RemoteOutputUnavailable, RemotePromptDelivery, RemotePromptOutcome as Outcome,
        RemotePromptPayload, StagePromptPartReply, StageRemotePromptPart, StageRemotePromptPartRpc,
    },
};
use collaboration_protocol::{
    MAX_CONTROL_FRAME_BYTES, MessageDelivery, SessionRef as Caller,
    remote_sessions::{
        ListWorkspaceSessionsReply, PromptRemoteSessionRefusal as Refusal, RemoteControlResult,
        RemotePromptInput, RemotePromptResult, RemoteSessionAction, RemoteSessionError as Error,
        SessionRef, WorkspaceSessionsInput,
    },
};
use router_clock::ClockInstant;
use std::time::Duration;
use switchboard_message_system::{CentralWorkOutcome as Call, RegisteredWorkLink};
use workspace_ids::SessionOperationId;

fn response<T>(result: Call<T>) -> Result<T, Error> {
    match result {
        Call::Answered(result) => Ok(result),
        Call::RefusedByCentral(_) => Err(Error::AuthenticationRequired),
        Call::AnswerLost(_) => Err(Error::OutcomeUnknown),
        Call::RefusedByLink(_) | Call::NotReached(_) => Err(Error::Unavailable),
    }
}

impl ProviderSessionRegistration {
    pub async fn workspace_sessions_list(
        &self,
        caller: &Caller,
        input: WorkspaceSessionsInput,
    ) -> Result<ListWorkspaceSessionsReply, Error> {
        if input
            .caller_session_id
            .as_ref()
            .is_some_and(|id| id != &caller.session_id)
        {
            return Err(Error::AuthenticationRequired);
        }
        let (link, caller_session) = self
            .session_request_proof(caller)
            .await
            .map_err(|_| Error::AuthenticationRequired)?;
        let request = ListWorkspaceSessions {
            caller_session,
            machine_id: input.machine_id,
            workspace_id: input.workspace_id,
            mode: input.mode,
            limit: input.limit,
            cursor: input.cursor,
        };
        match response(
            self.calls
                .call_on::<ListWorkspaceSessionsRpc>(
                    &link,
                    link.enrollment().organization_id.clone(),
                    request,
                    self.clock.monotonic_now().after(CALL_BUDGET),
                )
                .await,
        )? {
            ListWorkspaceSessionsReply::Refused { reason } => Err(Error::Refused { reason }),
            listed @ ListWorkspaceSessionsReply::Listed { .. } => Ok(listed),
        }
    }

    pub async fn control_remote_session(
        &self,
        caller: &Caller,
        target: SessionRef,
        action: RemoteSessionAction,
    ) -> Result<RemoteControlResult, Error> {
        let (link, caller_session) = self
            .session_request_proof(caller)
            .await
            .map_err(|_| Error::AuthenticationRequired)?;
        let request = ControlRemoteSession {
            caller_session,
            target_machine_id: target.machine_id.clone(),
            target_session_id: target.session_id.clone(),
            action,
        };
        match response(
            self.calls
                .call_on::<ControlRemoteSessionRpc>(
                    &link,
                    link.enrollment().organization_id.clone(),
                    request,
                    self.clock.monotonic_now().after(CALL_BUDGET),
                )
                .await,
        )? {
            ControlRemoteSessionReply::Saved {
                state,
                target_notified,
            } => Ok(RemoteControlResult::RemoteSaved {
                target,
                state,
                target_notified,
            }),
            ControlRemoteSessionReply::Refused { reason } => Err(Error::Refused { reason }),
        }
    }

    pub async fn prompt_remote_session(
        &self,
        caller: &Caller,
        input: RemotePromptInput,
        timeout: Duration,
    ) -> Result<RemotePromptResult, Error> {
        let deadline = self.clock.monotonic_now().after(timeout);
        let (link, proof) = self
            .session_request_proof(caller)
            .await
            .map_err(|_| Error::AuthenticationRequired)?;
        let id = input
            .operation_id
            .as_str()
            .parse()
            .map_err(|_| Error::PromptRefused {
                reason: Refusal::InvalidPayload {},
            })?;
        let text = input.text.as_str();
        let payload = if text.len() > REMOTE_PROMPT_PART_MAX_BYTES {
            RemotePromptPayload::Staged {
                total_bytes: u32::try_from(text.len()).map_err(|_| Error::InvalidReply)?,
                sha512: digest(text),
            }
        } else {
            RemotePromptPayload::Inline {
                text: text
                    .to_owned()
                    .try_into()
                    .map_err(|_| Error::InvalidReply)?,
            }
        };
        let submission = RemoteTurn {
            registration: self,
            input: &input,
            id,
            proof,
            payload,
            deadline,
        };
        let mut waiter = self
            .prompt_waiters
            .lock()
            .await
            .register(submission.id.clone(), input.target.clone())
            .map_err(|reason| Error::PromptRefused { reason })?;
        let result = router_clock::timeout_at(
            self.clock.as_ref(),
            deadline,
            submission.run(link, &mut waiter),
        )
        .await;
        self.prompt_waiters
            .lock()
            .await
            .finish(&submission.id, &waiter);
        match result {
            Ok(outcome) => outcome,
            Err(_) => Ok(RemotePromptResult::RemotePending {
                target: input.target,
                operation_id: input.operation_id,
            }),
        }
    }
}

struct RemoteTurn<'a> {
    registration: &'a ProviderSessionRegistration,
    input: &'a RemotePromptInput,
    id: SessionOperationId,
    proof: SessionRequestProof,
    payload: RemotePromptPayload,
    deadline: ClockInstant,
}

impl RemoteTurn<'_> {
    fn call_deadline(&self) -> ClockInstant {
        self.deadline
            .min(self.registration.clock.monotonic_now().after(CALL_BUDGET))
    }

    async fn stage(&self, link: &RegisteredWorkLink) -> Result<(), Error> {
        let RemotePromptPayload::Staged {
            total_bytes,
            sha512,
        } = &self.payload
        else {
            return Ok(());
        };
        let mut offset = 0;
        loop {
            let (chunk, next) =
                part_at(self.input.text.as_str(), offset as usize).ok_or(Error::InvalidReply)?;
            let request = StageRemotePromptPart {
                caller_session: self.proof.clone(),
                operation_id: self.id.clone(),
                target_machine_id: self.input.target.machine_id.clone(),
                target_session_id: self.input.target.session_id.clone(),
                total_bytes: *total_bytes,
                sha512: sha512.clone(),
                offset,
                chunk,
            };
            let reply = response(
                self.registration
                    .calls
                    .call_on::<StageRemotePromptPartRpc>(
                        link,
                        link.enrollment().organization_id.clone(),
                        request,
                        self.call_deadline(),
                    )
                    .await,
            )?;
            if let StagePromptPartReply::Refused { reason } = reply {
                return Err(Error::PromptRefused { reason });
            }
            let Some(remaining) = next else { return Ok(()) };
            offset = remaining;
        }
    }

    async fn run(
        &self,
        mut link: RegisteredWorkLink,
        waiter: &mut tokio::sync::watch::Receiver<Option<Outcome>>,
    ) -> Result<RemotePromptResult, Error> {
        let mut restaged = false;
        let mut retries = 2;
        let mut accepted = false;
        let mut uncertain = false;
        let request = PromptRemoteSession {
            caller_session: self.proof.clone(),
            operation_id: self.id.clone(),
            target_machine_id: self.input.target.machine_id.clone(),
            target_session_id: self.input.target.session_id.clone(),
            effort: self.input.effort.clone(),
            payload: self.payload.clone(),
            delivery: match self.input.delivery {
                MessageDelivery::Auto => RemotePromptDelivery::Auto,
                MessageDelivery::Steer => RemotePromptDelivery::Steer,
                MessageDelivery::Queue => RemotePromptDelivery::Queue,
            },
        };
        self.stage(&link).await?;
        let outcome = loop {
            // An earlier attempt may finish while a retry or catch-up is
            // in flight. Never leave its verified push behind a lost reply.
            let submission = tokio::select! {
                biased;
                pushed = Self::pushed(waiter), if accepted || uncertain => break pushed?,
                result = self.registration.calls.call_on::<PromptRemoteSessionRpc>(
                    &link,
                    link.enrollment().organization_id.clone(),
                    request.clone(),
                    self.call_deadline(),
                ) => result,
            };
            // Central maps a lost target reply to Unavailable. Neither hop can
            // establish non-delivery once an earlier attempt may have run.
            match submission {
                Call::Answered(Submission::Refused {
                    reason: Refusal::Unavailable {},
                })
                | Call::AnswerLost(_) => {
                    uncertain = true;
                    if !accepted
                        && retries > 0
                        && self.registration.registered_link().as_ref().ok() == Some(&link)
                    {
                        retries -= 1;
                        continue;
                    }
                }
                Call::Answered(Submission::Refused {
                    reason: Refusal::MachineOffline {},
                })
                | Call::NotReached(_)
                | Call::RefusedByLink(_)
                    if accepted || uncertain => {}
                Call::Answered(Submission::Settled { outcome }) => break outcome,
                Call::Answered(Submission::Refused {
                    reason: Refusal::StagedPromptMissing {},
                }) if !restaged && matches!(self.payload, RemotePromptPayload::Staged { .. }) => {
                    restaged = true;
                    self.stage(&link).await?;
                    continue;
                }
                Call::Answered(Submission::Refused { reason }) => {
                    return Err(Error::PromptRefused { reason });
                }
                Call::Answered(Submission::Accepted { operation_id })
                    if operation_id != self.id =>
                {
                    return Err(Error::InvalidReply);
                }
                Call::Answered(Submission::Accepted { .. }) => accepted = true,
                Call::RefusedByCentral(_) => return Err(Error::AuthenticationRequired),
                Call::RefusedByLink(_) | Call::NotReached(_) => return Err(Error::Unavailable),
            }
            // prompt_remote_session bounds this wait and every submission with
            // the same absolute deadline, preserving the ID in RemotePending.
            tokio::select! {
                biased;
                pushed = Self::pushed(waiter) => break pushed?,
                replacement = self.registration.calls.next_registered_link(Some(&link)) => {
                    let new = replacement.and_then(Result::ok).ok_or(Error::Unavailable)?;
                    if new.enrollment() != link.enrollment() {
                        return Err(Error::AuthenticationRequired);
                    }
                    // One catch-up per replacement link, even if its answer is lost.
                    retries = 0;
                    link = new;
                }
            }
        };
        self.finish(&link, outcome).await
    }

    async fn pushed(
        waiter: &mut tokio::sync::watch::Receiver<Option<Outcome>>,
    ) -> Result<Outcome, Error> {
        waiter.changed().await.map_err(|_| Error::OutcomeUnknown)?;
        waiter
            .borrow_and_update()
            .clone()
            .ok_or(Error::InvalidReply)
    }

    async fn finish(
        &self,
        link: &RegisteredWorkLink,
        outcome: Outcome,
    ) -> Result<RemotePromptResult, Error> {
        let target = self.input.target.clone();
        let operation_id = self.input.operation_id.clone();
        match outcome {
            Outcome::Steered { turn_approver } => Ok(RemotePromptResult::RemoteSteered {
                target,
                operation_id,
                turn_approver,
            }),
            Outcome::Completed {
                stop_reason,
                total_bytes,
                first_chunk,
                mut next_offset,
            } => {
                let mut text = first_chunk.as_str().to_owned();
                if total_bytes as usize > MAX_CONTROL_FRAME_BYTES {
                    return Err(Error::InvalidReply);
                }
                while let Some(offset) = next_offset {
                    if offset as usize != text.len() || offset >= total_bytes {
                        return Err(Error::InvalidReply);
                    }
                    let request = ReadRemotePromptPart {
                        caller_session: self.proof.clone(),
                        operation_id: self.id.clone(),
                        target_machine_id: target.machine_id.clone(),
                        target_session_id: target.session_id.clone(),
                        offset,
                    };
                    let reply = self
                        .registration
                        .calls
                        .call_on::<ReadRemotePromptPartRpc>(
                            link,
                            link.enrollment().organization_id.clone(),
                            request,
                            self.call_deadline(),
                        )
                        .await;
                    match reply {
                        Call::Answered(ReadPromptPartReply::Part {
                            chunk,
                            offset: received,
                            total_bytes: total,
                            next_offset: next,
                        }) => {
                            if total != total_bytes
                                || received != offset
                                || chunk.as_str().is_empty()
                            {
                                return Err(Error::InvalidReply);
                            }
                            text.push_str(chunk.as_str());
                            next_offset = next;
                        }
                        Call::Answered(ReadPromptPartReply::OutputUnavailable { reason }) => {
                            return Err(output_error(reason));
                        }
                        // The turn already finished. Keep its ID so a repeat can
                        // retrieve the answer without starting a new turn.
                        Call::Answered(ReadPromptPartReply::Refused {
                            reason: Refusal::MachineOffline {} | Refusal::Unavailable {},
                        })
                        | Call::NotReached(_)
                        | Call::RefusedByLink(_)
                        | Call::AnswerLost(_) => {
                            return Ok(RemotePromptResult::RemotePending {
                                target,
                                operation_id,
                            });
                        }
                        Call::Answered(ReadPromptPartReply::Refused { reason }) => {
                            return Err(Error::PromptRefused { reason });
                        }
                        Call::RefusedByCentral(_) => return Err(Error::AuthenticationRequired),
                    }
                }
                if text.len() != total_bytes as usize {
                    return Err(Error::InvalidReply);
                }
                Ok(RemotePromptResult::RemoteCompleted {
                    target,
                    operation_id,
                    stop_reason,
                    response: text,
                })
            }
            Outcome::OutputLimitExceeded {} => Err(Error::OutputLimitExceeded),
            Outcome::OutputUnavailable { reason } => Err(output_error(reason)),
            Outcome::OutcomeUnknown {} => Err(Error::OutcomeUnknown),
            Outcome::Failed { message } => Err(Error::Failed { message }),
        }
    }
}
fn output_error(reason: RemoteOutputUnavailable) -> Error {
    Error::OutputUnavailable {
        reason: match reason {
            RemoteOutputUnavailable::HostRestarted => "hostRestarted",
            RemoteOutputUnavailable::NotRetained => "notRetained",
        }
        .to_owned(),
    }
}

#[cfg(test)]
#[path = "remote_session_caller_test.rs"]
mod tests;
