//! Drive a scheduled prompt on a native Codex connection without queuing or retrying it.
use std::{
    collections::BTreeSet,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};

use codex_acp_adapter::{
    CodexApprovals, CodexTurn, HeldBindingCheckout, NativeReply, UnmaterializedBindingStore,
};
use codex_native_integration::{
    NativeConnectionError as Error, NativeOperation as Op, NativePayloadSchemas,
    NativeProtocolConnection as Connection, required_tool_server_failure,
};
use collaboration_protocol::SessionRef;
use futures_util::future::BoxFuture;
use provider_session_machines::native_scheduled_prompt::{
    HeldBindingDisposition as Held, NativeEntryMode as Entry, NativeObservationEvent as Event,
    NativeReadObservation as Read, NativeRunFailureKind as Failure,
    NativeScheduleRunMachine as Machine, NativeStartRefusal as Refusal,
    NativeStartTurnObservation as Start, ObservationDecision as Decision, StartTurnDecision,
};
use router_clock::{ClockInstant, RuntimeClock, timeout_at};
use serde_json::{Value, json};
use session_event_model::{PromptContent, StopReason, TurnLostReason};
use tokio_util::sync::CancellationToken;
use workspace_model::s4b_schedule_wire::{ScheduleRunOutcome as Outcome, StartFailureReason};

use crate::{
    CodexBackendDirectory, CodexBackendUse, UnmaterializedThreadHolder,
    helper_turn_notifier::{HelperTurnFact, HelperTurnNotifier, HelperTurnOutcome},
    native_thread_status::{
        NativeThreadStatus as Status, missing_not_loaded, resume_status, thread_status,
    },
    scheduled_prompt_outcomes::{
        ScheduledPromptOutcomes, ScheduledPromptTier, ScheduledPromptTierOutcome,
    },
    unmaterialized_thread_holder::HeldBindingCleanup,
};

const NATIVE_PRE_START_BUDGET: Duration = Duration::from_secs(30);

async fn require_schedulable(
    holder: &UnmaterializedThreadHolder,
    thread: &str,
    clock: &dyn RuntimeClock,
    deadline: ClockInstant,
) -> Result<(), Refusal> {
    use collaboration_protocol::ConversationOperationFailureKind as Kind;
    let Some(access) = holder.managed_access() else {
        return Ok(());
    };
    match timeout_at(clock, deadline, access.require_open(thread)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(Kind::SessionClosed | Kind::SessionArchived)) => Err(Refusal::SessionBlocked),
        Ok(Err(Kind::NotFound | Kind::ProviderSessionNotFound)) => Err(Refusal::SessionGone),
        Ok(Err(Kind::Busy)) => Err(Refusal::SessionBusy),
        Ok(Err(_)) | Err(_) => Err(Refusal::InternalFault),
    }
}

#[derive(Clone)]
pub struct NativeScheduledPromptRunner {
    servers: Arc<dyn CodexBackendDirectory>,
    holder: Arc<UnmaterializedThreadHolder>,
    clock: Arc<dyn RuntimeClock>,
    active_threads: Arc<Mutex<BTreeSet<String>>>,
    helper_turn_notifier: Option<HelperTurnNotifier>,
}

#[path = "scheduled_thread_lease.rs"]
mod scheduled_thread_lease;
use scheduled_thread_lease::ScheduledThreadLease;

#[path = "scheduled_turn_recovery.rs"]
mod recovery;
impl ScheduledPromptTier for NativeScheduledPromptRunner {
    fn recover_codex<'a>(
        &'a self,
        session: &'a str,
        turn: &'a str,
        deadline: Option<i64>,
        reporter: &'a dyn ScheduledPromptOutcomes,
    ) -> BoxFuture<'a, ScheduledPromptTierOutcome> {
        Box::pin(async move {
            self.recover_turn(session, turn, deadline, reporter).await;
            ScheduledPromptTierOutcome::Handled
        })
    }
    fn try_execute<'a>(
        &'a self,
        session_id: &'a str,
        instruction: &'a str,
        reporter: &'a dyn ScheduledPromptOutcomes,
    ) -> BoxFuture<'a, ScheduledPromptTierOutcome> {
        Box::pin(async move {
            if let Err(refusal) = self
                .run(session_id, instruction, Some(reporter), None, None)
                .await
            {
                let reason = match refusal {
                    Refusal::SessionBusy => StartFailureReason::SessionBusy,
                    Refusal::InternalFault => StartFailureReason::InternalFault,
                    Refusal::SessionGone => StartFailureReason::SessionGone,
                    Refusal::SessionBlocked => StartFailureReason::SessionBlocked,
                };
                reporter.report(Outcome::StartFailed { reason }).await;
            }
            ScheduledPromptTierOutcome::Handled
        })
    }
}

#[derive(Debug)]
pub enum ManagedPromptOutcome {
    Completed(Option<collaboration_protocol::MessageText>),
    Unavailable(collaboration_protocol::ConversationOutputUnavailableReason),
    Failed(&'static str),
    Unknown,
}

impl NativeScheduledPromptRunner {
    pub async fn run_managed_prompt(
        &self,
        session_id: &str,
        text: &str,
        effort: Option<&str>,
    ) -> ManagedPromptOutcome {
        self.run_managed_prompt_with_turn(session_id, text, effort)
            .await
            .0
    }
    /// Preserve the exact id accepted by Codex even when other clients use the thread.
    pub async fn run_managed_prompt_with_turn(
        &self,
        session_id: &str,
        text: &str,
        effort: Option<&str>,
    ) -> (ManagedPromptOutcome, Option<String>) {
        let accepted = std::sync::OnceLock::new();
        let outcome = self
            .run(session_id, text, None, effort, Some(&accepted))
            .await
            .unwrap_or_else(|reason| {
                ManagedPromptOutcome::Failed(match reason {
                    Refusal::SessionBusy => "Session busy",
                    Refusal::InternalFault => "Internal fault on the Mac",
                    Refusal::SessionGone => "Session unavailable",
                    Refusal::SessionBlocked => "Session blocked",
                })
            });
        (outcome, accepted.into_inner())
    }

    pub fn new(
        servers: impl Into<Arc<dyn CodexBackendDirectory>>,
        holder: Arc<UnmaterializedThreadHolder>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            servers: servers.into(),
            holder,
            clock,
            active_threads: Arc::default(),
            helper_turn_notifier: None,
        }
    }

    #[must_use]
    pub fn with_helper_turn_notifier(mut self, notifier: HelperTurnNotifier) -> Self {
        self.helper_turn_notifier = Some(notifier);
        self
    }

    async fn run(
        &self,
        id: &str,
        instruction: &str,
        reporter: Option<&dyn ScheduledPromptOutcomes>,
        effort: Option<&str>,
        accepted: Option<&std::sync::OnceLock<String>>,
    ) -> Result<ManagedPromptOutcome, Refusal> {
        let deadline = self.clock.monotonic_now().after(NATIVE_PRE_START_BUDGET);
        let thread = uuid::Uuid::parse_str(id)
            .map_err(|_| Refusal::SessionGone)?
            .to_string();
        PromptContent::text(instruction.to_owned()).map_err(|_| Refusal::SessionBlocked)?;
        require_schedulable(&self.holder, &thread, self.clock.as_ref(), deadline).await?;
        let _lease = ScheduledThreadLease::try_acquire(&self.active_threads, &thread)?;
        let target = SessionRef {
            endpoint: self.servers.shared().endpoint.clone(),
            session_id: thread
                .clone()
                .try_into()
                .map_err(|_| Refusal::SessionGone)?,
        };
        // A server that has to start first takes its time. The limit before the turn starts
        // begins again afterwards.
        let backend = self
            .servers
            .for_session(&target, CodexBackendUse::Dispatch)
            .await
            .map_err(|refusal| {
                tracing::warn!(%refusal, "a scheduled run found no Codex server");
                Refusal::SessionBusy
            })?;
        let deadline = self.clock.monotonic_now().after(NATIVE_PRE_START_BUDGET);
        let admission = backend.gate.acquire().map_err(|_| Refusal::InternalFault)?;
        let schemas = admission.schemas().ok_or(Refusal::InternalFault)?;
        if !schemas.supports_server_messages()
            || ![Op::ReadThread, Op::ResumeThread, Op::StartTurn]
                .into_iter()
                .all(|op| schemas.supports_operation(op))
        {
            return Err(Refusal::InternalFault);
        }
        let attempt = Attempt {
            accepted,
            generation: admission.generation(),
            approvals: self.holder.approvals(),
            thread: &thread,
            holder: &self.holder,
            schemas: &schemas,
            clock: self.clock.as_ref(),
            reporter,
            effort,
            retired: admission.retirement(),
            deadline,
            helper_turn_notifier: self.helper_turn_notifier.as_ref(),
        };
        let restored = attempt
            .before_start(async { Ok(self.holder.restore_managed_bearer(&thread).await) })
            .await
            .map_err(|_| Refusal::InternalFault)?;
        if let Err(error) = restored {
            return Err(attempt.refusal_without_tools(&error).await);
        }
        match self.holder.checkout(&thread) {
            HeldBindingCheckout::Busy => Err(Refusal::SessionBusy),
            HeldBindingCheckout::Ready(mut binding) => {
                let mut cleanup = HeldBindingCleanup::new(&self.holder, &binding);
                if binding.generation() != admission.generation() {
                    return Err(Refusal::InternalFault);
                }
                let result = attempt
                    .submit(
                        binding.connection_mut(),
                        Machine::new(Entry::HeldUnmaterialized),
                        instruction,
                    )
                    .await;
                if matches!(result, Err((_, Held::Restore))) {
                    self.holder.restore(*binding);
                    cleanup.disarm();
                } else {
                    cleanup.finish();
                }
                result.map_err(|(reason, _)| reason)
            }
            HeldBindingCheckout::Missing => {
                let mut connection = attempt
                    .before_start(Connection::connect(admission.backend_path()))
                    .await
                    .map_err(|_| Refusal::InternalFault)?;
                let mut machine = Machine::new(Entry::PersistedOrLive);
                machine.on_read_thread(attempt.read(&mut connection).await)?;
                require_schedulable(&self.holder, &thread, self.clock.as_ref(), deadline).await?;
                let config = attempt
                    .before_start(async { Ok(self.holder.managed_thread_config(&thread).await) })
                    .await
                    .map_err(|_| Refusal::InternalFault)?;
                let config = match config {
                    Ok(config) => config,
                    Err(error) => return Err(attempt.refusal_without_tools(&error).await),
                };
                let mut params =
                    serde_json::Map::from_iter([("threadId".to_owned(), json!(thread))]);
                if let Some(resume) = config {
                    if let Some(permissions) = resume.permissions {
                        params.insert("permissions".to_owned(), Value::String(permissions));
                    }
                    if !resume.config.is_empty() {
                        params.insert("config".to_owned(), Value::Object(resume.config));
                    }
                }
                let resume = attempt
                    .request(&mut connection, Op::ResumeThread, Value::Object(params))
                    .await;
                if resume.is_err()
                    && let Some(reason) = connection
                        .take_last_rejection()
                        .as_ref()
                        .and_then(required_tool_server_failure)
                {
                    tracing::warn!(thread, reason, "a scheduled thread cannot have its tools");
                    return Err(Refusal::SessionBlocked);
                }
                machine.on_resume_thread(resume_status(resume, &thread))?;
                attempt
                    .submit(&mut connection, machine, instruction)
                    .await
                    .map_err(|(reason, _)| reason)
            }
        }
    }
}

struct Attempt<'a> {
    accepted: Option<&'a std::sync::OnceLock<String>>,
    generation: &'a collaboration_protocol::CodexGeneration,
    approvals: &'a CodexApprovals,
    thread: &'a str,
    holder: &'a UnmaterializedThreadHolder,
    schemas: &'a NativePayloadSchemas,
    clock: &'a dyn RuntimeClock,
    reporter: Option<&'a dyn ScheduledPromptOutcomes>,
    effort: Option<&'a str>,
    retired: CancellationToken,
    deadline: ClockInstant,
    helper_turn_notifier: Option<&'a HelperTurnNotifier>,
}

#[path = "scheduled_turn_guard.rs"]
mod turn_guard;
use turn_guard::{ScheduledTurnGuard, helper_turn_outcome};
#[path = "scheduled_prompt_admission.rs"]
mod scheduled_prompt_admission;

impl Attempt<'_> {
    async fn submit(
        &self,
        connection: &mut Connection,
        mut machine: Machine,
        instruction: &str,
    ) -> Result<ManagedPromptOutcome, (Refusal, Held)> {
        require_schedulable(self.holder, self.thread, self.clock, self.deadline)
            .await
            .map_err(|reason| match reason {
                Refusal::SessionBlocked | Refusal::SessionGone => (reason, Held::Finish),
                Refusal::SessionBusy | Refusal::InternalFault => (reason, Held::Restore),
            })?;
        let now = self.clock.utc_now();
        let seconds =
            u64::try_from(now.timestamp()).map_err(|_| (Refusal::InternalFault, Held::Restore))?;
        let message_id = uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            seconds,
            now.timestamp_subsec_nanos(),
        ));
        let mut params = json!({"threadId":self.thread,"input":[{"type":"text","text":instruction}],"clientUserMessageId":message_id.to_string()});
        if let Some(effort) = self.effort {
            params
                .as_object_mut()
                .ok_or((Refusal::SessionBlocked, Held::Restore))?
                .insert("effort".into(), json!(effort));
        }
        if self.retired.is_cancelled()
            || self.clock.monotonic_now() >= self.deadline
            || !machine.on_begin_submission()
        {
            return Err((Refusal::InternalFault, Held::Restore));
        }
        // A TUI or wake can still race the idle check. Observe the ID Codex actually returns.
        if let Some(reporter) = self.reporter {
            reporter.mark_submission_started();
        }
        let result = self.request(connection, Op::StartTurn, params).await;
        let turn = result
            .as_ref()
            .ok()
            .and_then(|response| response.pointer("/turn/id"))
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty());
        let start = match &result {
            Ok(_) if turn.is_some() => Start::Accepted,
            Ok(_) => Start::AcceptedMissingTurnId,
            Err(Error::Rejected { .. }) => Start::Rejected {
                follow_up_read: Some(self.read(connection).await),
            },
            Err(Error::InvalidInput) => Start::InvalidInput,
            Err(Error::Unavailable | Error::UnavailableWithCause(_)) => Start::Unavailable,
            Err(Error::Protocol | Error::OutcomeUnknown | Error::OutcomeUnknownWithCause(_)) => {
                Start::AmbiguousOrTimeout
            }
        };
        match machine.on_start_turn(start) {
            Some(StartTurnDecision::DefinitivelyUnsent { reason, held }) => {
                return Err((reason, held));
            }
            Some(StartTurnDecision::AmbiguousAfterDispatch) | None => {
                return Ok(ManagedPromptOutcome::Unknown);
            }
            Some(StartTurnDecision::TurnAccepted) => {}
        }
        let Some(turn) = turn else {
            return Ok(ManagedPromptOutcome::Unknown);
        };
        if let Some(accepted) = self.accepted {
            let _ = accepted.set(turn.to_owned());
        }
        let reader = self
            .approvals
            .accept_turn(self.generation, self.thread, turn);
        let mut turn_guard = self
            .helper_turn_notifier
            .map(|notifier| ScheduledTurnGuard::start(notifier, self.clock, self.thread, turn));
        if let Some(reporter) = self.reporter {
            reporter.observe_target("codex-local".to_owned(), Some(turn.to_owned()));
            reporter
                .report(Outcome::TurnAccepted {
                    accepted_at: self.clock.utc_now(),
                })
                .await;
        }
        let mut answer = codex_acp_adapter::FinalReplySelection::default();
        let observed = self
            .observe(connection, &mut machine, turn, &mut answer, reader)
            .await;
        if let Some(guard) = turn_guard.as_mut() {
            guard.finish(helper_turn_outcome(observed));
        }
        match observed {
            Ok(()) => {
                if let Some(reporter) = self.reporter {
                    reporter.report(Outcome::TurnFinished {}).await;
                }
                Ok(match answer.into_text() {
                    Ok(text) => ManagedPromptOutcome::Completed(text),
                    Err(reason) => ManagedPromptOutcome::Unavailable(reason),
                })
            }
            Err(kind) => {
                if let Some(reporter) = self.reporter
                    && let Ok(summary) = native_failure_summary(kind).to_owned().try_into()
                {
                    reporter.report(Outcome::TurnFailed { summary }).await;
                }
                Ok(ManagedPromptOutcome::Failed(native_failure_summary(kind)))
            }
        }
    }

    async fn observe(
        &self,
        connection: &mut Connection,
        machine: &mut Machine,
        turn: &str,
        answer: &mut codex_acp_adapter::FinalReplySelection,
        mut reader: Option<CodexTurn>,
    ) -> Result<(), Failure> {
        loop {
            let mut msg = tokio::select! {
                biased;
                ()=self.retired.cancelled()=>return Err(Failure::SessionEnded),
                Some(reply)=async{match &mut reader{Some(owner)=>owner.next_reply().await,None=>std::future::pending().await}}=>{
                    write_reply(connection, &mut reader,reply).await?;
                    continue;
                }
                message=connection.next_message()=>match message{
                    Ok(msg)=>msg,
                    Err(_)=>{
                        if let Some(owner)=&mut reader{owner.connection_lost();}
                        return Err(Failure::SessionEnded);
                    }
                }
            };
            if msg.get("id").is_some_and(Value::is_null)
                && let Some(object) = msg.as_object_mut()
            {
                object.remove("id");
            }
            let event = if !self.schemas.validates_server_message(&msg) {
                Event::InvalidServerMessage
            } else if msg.pointer("/params/threadId").and_then(Value::as_str) != Some(self.thread) {
                // Also a sign-in refresh, which goes to every client: the first answer, also an
                // error, ends it, so the person's own Codex answers.
                Event::Unrelated
            } else if msg.get("id").is_some() {
                Event::ServerCallback
            } else {
                if self.reporter.is_none() {
                    answer.observe_completed_item(self.thread, turn, &msg);
                }
                if let Some(owner) = &mut reader {
                    owner.observe_file_change(&msg);
                }
                match msg.get("method").and_then(Value::as_str) {
                    Some("serverRequest/resolved") => Event::ServerRequestResolved,
                    Some("turn/completed")
                        if msg.pointer("/params/turn/id").and_then(Value::as_str) == Some(turn) =>
                    {
                        Event::TurnCompleted(crate::native_thread_status::turn_status(&msg))
                    }
                    _ => Event::Unrelated,
                }
            };
            match machine.observe(event) {
                Decision::Ignore => {}
                Decision::HandleCallback | Decision::WithdrawRequest => {
                    let reply = if let Some(owner) = &mut reader {
                        owner.handle_callback(&msg)
                    } else if let codex_acp_adapter::CodexAdmission::Denied(reason) =
                        self.approvals.replay(self.generation, &msg)
                    {
                        msg.get("id").map(|id| NativeReply {
                            id: id.clone(),
                            result: Err(reason),
                        })
                    } else {
                        None
                    };
                    if let Some(reply) = reply {
                        write_reply(connection, &mut reader, reply).await?;
                    }
                }
                terminal @ (Decision::Finish | Decision::Fail(_)) => {
                    if let Some(owner) = &mut reader {
                        owner.completed();
                        if owner.flush_replies(connection).await.is_err() {
                            tracing::warn!("Could not flush Codex replies after turn completion");
                        }
                    }
                    return if let Decision::Fail(kind) = terminal {
                        Err(kind)
                    } else {
                        Ok(())
                    };
                }
            }
        }
    }
}

async fn write_reply(
    connection: &mut Connection,
    reader: &mut Option<CodexTurn>,
    reply: NativeReply,
) -> Result<(), Failure> {
    if reply.write(connection).await.is_err() {
        if let Some(owner) = reader {
            owner.connection_lost();
        }
        return Err(Failure::SessionEnded);
    }
    Ok(())
}

fn native_failure_summary(kind: Failure) -> &'static str {
    match kind {
        Failure::TurnStopped => "The scheduled turn stopped before completing.",
        Failure::SessionEnded => {
            "The native Codex session ended before the scheduled turn completed."
        }
        Failure::ProtocolViolation => {
            "The native Codex session sent an unexpected message before the scheduled turn completed."
        }
    }
}

#[cfg(test)]
#[path = "native_scheduled_prompt_fixture.rs"]
mod test_support;

#[cfg(test)]
#[path = "native_scheduled_prompt_runner_test.rs"]
mod tests;

#[cfg(test)]
#[path = "native_scheduled_prompt_notifier_test.rs"]
mod notifier_tests;

#[cfg(test)]
#[path = "native_scheduled_prompt_runner_codex_app_server_test.rs"]
mod codex_app_server_tests;
