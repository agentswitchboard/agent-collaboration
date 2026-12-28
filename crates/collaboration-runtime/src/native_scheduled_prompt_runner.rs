//! Drive a scheduled prompt on a native Codex connection without queuing or retrying it.
use std::{
    collections::BTreeSet,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};

use codex_acp_adapter::{HeldBindingCheckout, NativeRefusalLog, UnmaterializedBindingStore};
use codex_native_integration::{
    NativeConnectionError as Error, NativeOperation as Op, NativePayloadSchemas,
    NativeProtocolConnection as Connection, required_tool_server_failure,
};
use futures_util::{FutureExt, future::BoxFuture};
use provider_session_machines::native_scheduled_prompt::{
    HeldBindingDisposition as Held, NativeEntryMode as Entry, NativeObservationEvent as Event,
    NativeReadObservation as Read, NativeRunFailureKind as Failure,
    NativeScheduleRunMachine as Machine, NativeStartRefusal as Refusal,
    NativeStartTurnObservation as Start, ObservationDecision as Decision, StartTurnDecision,
};
use router_clock::{ClockInstant, RuntimeClock, timeout_at};
use serde_json::{Value, json};
use session_event_model::{
    PromptContent, StopReason, TurnLostReason,
    managed_interaction_refusal::ManagedInteractionRefusal,
};
use tokio_util::sync::CancellationToken;
use workspace_model::s4b_schedule_wire::{ScheduleRunOutcome as Outcome, StartFailureReason};

use crate::{
    NativeControlBackend, UnmaterializedThreadHolder,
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
const LOADED_AT_READ_APPROVAL_GRACE: Duration = Duration::from_secs(60);
const CALLBACK_REFUSAL_BUDGET: Duration = Duration::from_secs(5);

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
        Ok(Err(_)) | Err(_) => Err(Refusal::SessionBusy),
    }
}

#[derive(Clone)]
pub struct NativeScheduledPromptRunner {
    backend: NativeControlBackend,
    holder: Arc<UnmaterializedThreadHolder>,
    clock: Arc<dyn RuntimeClock>,
    active_threads: Arc<Mutex<BTreeSet<String>>>,
    helper_turn_notifier: Option<HelperTurnNotifier>,
}

#[path = "scheduled_thread_lease.rs"]
mod scheduled_thread_lease;
use scheduled_thread_lease::ScheduledThreadLease;

impl ScheduledPromptTier for NativeScheduledPromptRunner {
    fn try_execute<'a>(
        &'a self,
        session_id: &'a str,
        instruction: &'a str,
        reporter: &'a dyn ScheduledPromptOutcomes,
    ) -> BoxFuture<'a, ScheduledPromptTierOutcome> {
        Box::pin(async move {
            if let Err(refusal) = self
                .run(session_id, instruction, Some(reporter), None)
                .await
            {
                let reason = match refusal {
                    Refusal::SessionBusy => StartFailureReason::SessionBusy,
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
        self.run(session_id, text, None, effort)
            .await
            .unwrap_or_else(|reason| {
                ManagedPromptOutcome::Failed(match reason {
                    Refusal::SessionBusy => "Session busy",
                    Refusal::SessionGone => "Session unavailable",
                    Refusal::SessionBlocked => "Session blocked",
                })
            })
    }

    pub fn new(
        backend: NativeControlBackend,
        holder: Arc<UnmaterializedThreadHolder>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            backend,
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
    ) -> Result<ManagedPromptOutcome, Refusal> {
        let deadline = self.clock.monotonic_now().after(NATIVE_PRE_START_BUDGET);
        let thread = uuid::Uuid::parse_str(id)
            .map_err(|_| Refusal::SessionGone)?
            .to_string();
        PromptContent::text(instruction.to_owned()).map_err(|_| Refusal::SessionBlocked)?;
        require_schedulable(&self.holder, &thread, self.clock.as_ref(), deadline).await?;
        let _lease = ScheduledThreadLease::try_acquire(&self.active_threads, &thread)?;
        let admission = self
            .backend
            .gate
            .acquire()
            .map_err(|_| Refusal::SessionBusy)?;
        let schemas = admission.schemas().ok_or(Refusal::SessionBusy)?;
        if !schemas.supports_server_messages()
            || ![Op::ReadThread, Op::ResumeThread, Op::StartTurn]
                .into_iter()
                .all(|op| schemas.supports_operation(op))
        {
            return Err(Refusal::SessionBusy);
        }
        let attempt = Attempt {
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
            .map_err(|_| Refusal::SessionBusy)?;
        if let Err(error) = restored {
            return Err(attempt.refusal_without_tools(&error).await);
        }
        match self.holder.checkout(&thread) {
            HeldBindingCheckout::Busy => Err(Refusal::SessionBusy),
            HeldBindingCheckout::Ready(mut binding) => {
                let mut cleanup = HeldBindingCleanup::new(&self.holder, &binding);
                if binding.generation() != admission.generation() {
                    return Err(Refusal::SessionBusy);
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
                    .map_err(|_| Refusal::SessionBusy)?;
                let mut machine = Machine::new(Entry::PersistedOrLive);
                machine.on_read_thread(attempt.read(&mut connection).await)?;
                require_schedulable(&self.holder, &thread, self.clock.as_ref(), deadline).await?;
                let config = attempt
                    .before_start(async { Ok(self.holder.managed_thread_config(&thread).await) })
                    .await
                    .map_err(|_| Refusal::SessionBusy)?;
                let config = match config {
                    Ok(config) => config,
                    Err(error) => return Err(attempt.refusal_without_tools(&error).await),
                };
                let params = match config {
                    Some(config) => json!({"threadId":thread,"config":config}),
                    None => json!({"threadId":thread}),
                };
                let resume = attempt
                    .request(&mut connection, Op::ResumeThread, params)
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

struct ScheduledTurnGuard<'a> {
    notifier: &'a HelperTurnNotifier,
    clock: &'a dyn RuntimeClock,
    session_id: String,
    turn_id: String,
    ended: bool,
}

impl<'a> ScheduledTurnGuard<'a> {
    fn start(
        notifier: &'a HelperTurnNotifier,
        clock: &'a dyn RuntimeClock,
        session_id: &str,
        turn_id: &str,
    ) -> Self {
        notifier.observe_fact(HelperTurnFact::TurnStarted {
            session_id: session_id.to_owned(),
            turn_id: turn_id.to_owned(),
            input_id: None,
            started_at_ms: clock.utc_now().timestamp_millis(),
        });
        Self {
            notifier,
            clock,
            session_id: session_id.to_owned(),
            turn_id: turn_id.to_owned(),
            ended: false,
        }
    }

    fn finish(&mut self, outcome: HelperTurnOutcome) {
        if self.ended {
            return;
        }
        self.ended = true;
        self.notifier.observe_fact(HelperTurnFact::TurnEnded {
            session_id: self.session_id.clone(),
            turn_id: self.turn_id.clone(),
            outcome,
            at_ms: self.clock.utc_now().timestamp_millis(),
        });
    }
}

fn helper_turn_outcome(observed: &Result<(), Failure>) -> HelperTurnOutcome {
    match observed {
        Ok(()) => HelperTurnOutcome::Ended {
            stop_reason: StopReason::EndTurn,
            local_cause: None,
        },
        Err(Failure::TurnStopped) => HelperTurnOutcome::Ended {
            stop_reason: StopReason::Cancelled,
            local_cause: None,
        },
        Err(Failure::ApprovalUnavailable | Failure::ApprovalUnanswered) => {
            HelperTurnOutcome::ApprovalUnavailable
        }
        Err(Failure::SessionEnded) => HelperTurnOutcome::Lost {
            reason: TurnLostReason::ProviderRetired,
        },
        Err(Failure::ProtocolViolation) => HelperTurnOutcome::Lost {
            reason: TurnLostReason::ProviderTurnFailed,
        },
    }
}

impl Drop for ScheduledTurnGuard<'_> {
    fn drop(&mut self) {
        if !self.ended {
            self.finish(HelperTurnOutcome::Lost {
                reason: TurnLostReason::ProviderRetired,
            });
        }
    }
}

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
                Refusal::SessionBusy => (reason, Held::Restore),
            })?;
        let now = self.clock.utc_now();
        let seconds =
            u64::try_from(now.timestamp()).map_err(|_| (Refusal::SessionBusy, Held::Restore))?;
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
            return Err((Refusal::SessionBusy, Held::Restore));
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
        let mut turn_guard = self
            .helper_turn_notifier
            .map(|notifier| ScheduledTurnGuard::start(notifier, self.clock, self.thread, turn));
        if let Some(reporter) = self.reporter {
            reporter
                .report(Outcome::TurnAccepted {
                    accepted_at: self.clock.utc_now(),
                })
                .await;
        }
        let mut answer = codex_acp_adapter::FinalReplySelection::default();
        let observed = self
            .observe(connection, &mut machine, turn, &mut answer)
            .await;
        if let Some(guard) = turn_guard.as_mut() {
            guard.finish(helper_turn_outcome(&observed));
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
    ) -> Result<(), Failure> {
        let mut pending: Vec<PendingApproval> = Vec::new();
        loop {
            let next = pending.iter().min_by_key(|item| item.deadline);
            let mut callback = None;
            let event = tokio::select! {
                biased;
                () = self.retired.cancelled() => Event::ConnectionLostOrRetired,
                () = self.wait_for_grace(next) => {
                    // Drain buffered and immediately readable socket frames before expiry.
                    // A resolution still in flight at this poll can race the interrupt.
                    if let Some(result) = connection.next_message().now_or_never() {
                        match result {
                            Ok(msg) => self.parse_message(msg, turn, &mut callback,answer),
                            Err(_) => Event::ConnectionLostOrRetired,
                        }
                    } else if let Some(due) = next {
                        Event::ApprovalGraceElapsed(due.key.clone())
                    } else {
                        continue;
                    }
                }
                message = connection.next_message() => match message {
                    Ok(msg) => self.parse_message(msg, turn, &mut callback,answer),
                    Err(_) => Event::ConnectionLostOrRetired,
                }
            };
            match machine.observe(event) {
                Decision::Ignore => {}
                Decision::StartApprovalGrace(_) => {
                    pending.push(callback.ok_or(Failure::ProtocolViolation)?);
                }
                Decision::ClearApprovalGrace(key) => pending.retain(|item| item.key != key),
                Decision::RefuseCallbackAndFail {
                    request_key,
                    interrupt_turn,
                    kind,
                } => {
                    let request = callback
                        .or_else(|| pending.into_iter().find(|item| item.key == request_key))
                        .ok_or(Failure::ProtocolViolation)?;
                    request.log.warn_before_reply(
                        &request.id,
                        native_failure_summary(kind),
                        interrupt_turn,
                    );
                    self.refuse(connection, turn, request, interrupt_turn).await;
                    return Err(kind);
                }
                Decision::Finish => return Ok(()),
                Decision::Fail(kind) => return Err(kind),
            }
        }
    }

    async fn wait_for_grace(&self, next: Option<&PendingApproval>) {
        match next {
            Some(item) => self.clock.sleep_until(item.deadline).await,
            None => std::future::pending::<()>().await,
        }
    }

    fn parse_message(
        &self,
        mut msg: Value,
        turn: &str,
        callback: &mut Option<PendingApproval>,
        answer: &mut codex_acp_adapter::FinalReplySelection,
    ) -> Event {
        // The schema selector uses key presence. A null ID denotes a notification.
        if msg.get("id").is_some_and(Value::is_null)
            && let Some(object) = msg.as_object_mut()
        {
            object.remove("id");
        }
        if !self.schemas.validates_server_message(&msg) {
            return Event::InvalidServerMessage;
        }
        if self.reporter.is_none() {
            answer.observe_completed_item(self.thread, turn, &msg);
        }
        let method = msg.get("method").and_then(Value::as_str);
        let Some(params) = msg.get("params") else {
            return Event::Unrelated;
        };
        if params.get("threadId").and_then(Value::as_str) != Some(self.thread) {
            return Event::Unrelated;
        }
        if msg.get("id").is_some_and(|id| !id.is_null()) && msg.get("method").is_some() {
            let Some(method) = method else {
                return Event::InvalidServerMessage;
            };
            let source = params.get("turnId").and_then(Value::as_str);
            let matched_turn = source == Some(turn);
            let standalone = method == "mcpServer/elicitation/request" && source.is_none();
            if !(matched_turn || standalone) {
                return Event::Unrelated;
            }
            let Some(response) =
                ManagedInteractionRefusal::ApprovalsUnavailableOnBuild.codex_response(method)
            else {
                return Event::Unrelated;
            };
            let Some(id) = msg.get("id") else {
                return Event::InvalidServerMessage;
            };
            let key = id.to_string();
            *callback = Some(PendingApproval {
                log: NativeRefusalLog::from_callback(method, params),
                key: key.clone(),
                id: id.clone(),
                response,
                deadline: self
                    .clock
                    .monotonic_now()
                    .after(LOADED_AT_READ_APPROVAL_GRACE),
            });
            return Event::ServerCallback {
                request_key: key,
                matched_turn,
            };
        }
        match method {
            Some("serverRequest/resolved") => msg
                .pointer("/params/requestId")
                .map_or(Event::InvalidServerMessage, |id| {
                    Event::ServerRequestResolved(id.to_string())
                }),
            Some("turn/completed")
                if msg.pointer("/params/turn/id").and_then(Value::as_str) == Some(turn) =>
            {
                Event::TurnCompleted(crate::native_thread_status::turn_status(&msg))
            }
            _ => Event::Unrelated,
        }
    }

    async fn refuse(
        &self,
        connection: &mut Connection,
        turn: &str,
        request: PendingApproval,
        interrupt: bool,
    ) {
        let refusal = async {
            let _ = connection
                .submit_callback_response(request.id, request.response)
                .await;
            if interrupt && self.schemas.supports_operation(Op::InterruptTurn) {
                let _ = connection
                    .request_validated(
                        self.schemas,
                        Op::InterruptTurn,
                        json!({"threadId":self.thread,"turnId":turn}),
                    )
                    .await;
            }
        };
        tokio::select! {
            () = self.retired.cancelled() => {}
            _ = router_clock::timeout(self.clock, CALLBACK_REFUSAL_BUDGET, refusal) => {}
        }
    }
}

struct PendingApproval {
    log: NativeRefusalLog,
    key: String,
    id: Value,
    response: Value,
    deadline: ClockInstant,
}

fn native_failure_summary(kind: Failure) -> &'static str {
    match kind {
        Failure::TurnStopped => "The scheduled turn stopped before completing.",
        Failure::SessionEnded => {
            "The native Codex session ended before the scheduled turn completed."
        }
        Failure::ApprovalUnavailable => {
            "The scheduled turn needed an approval that this build cannot answer without an attached Codex client."
        }
        Failure::ApprovalUnanswered => {
            "The scheduled turn needed an approval that went unanswered."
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
