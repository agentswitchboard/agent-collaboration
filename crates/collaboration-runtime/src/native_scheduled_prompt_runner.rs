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

pub struct NativeScheduledPromptRunner {
    backend: NativeControlBackend,
    holder: Arc<UnmaterializedThreadHolder>,
    clock: Arc<dyn RuntimeClock>,
    active_threads: Mutex<BTreeSet<String>>,
    helper_turn_notifier: Option<HelperTurnNotifier>,
}

struct ScheduledThreadLease<'a> {
    active: &'a Mutex<BTreeSet<String>>,
    id: &'a str,
}

impl<'a> ScheduledThreadLease<'a> {
    fn try_acquire(active: &'a Mutex<BTreeSet<String>>, id: &'a str) -> Result<Self, Refusal> {
        if !active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_owned())
        {
            return Err(Refusal::SessionBusy);
        }
        Ok(Self { active, id })
    }
}

impl Drop for ScheduledThreadLease<'_> {
    fn drop(&mut self) {
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(self.id);
    }
}

impl ScheduledPromptTier for NativeScheduledPromptRunner {
    fn try_execute<'a>(
        &'a self,
        session_id: &'a str,
        instruction: &'a str,
        reporter: &'a dyn ScheduledPromptOutcomes,
    ) -> BoxFuture<'a, ScheduledPromptTierOutcome> {
        Box::pin(async move {
            if let Err(refusal) = self.run(session_id, instruction, reporter).await {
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

impl NativeScheduledPromptRunner {
    pub fn new(
        backend: NativeControlBackend,
        holder: Arc<UnmaterializedThreadHolder>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            backend,
            holder,
            clock,
            active_threads: Mutex::default(),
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
        reporter: &dyn ScheduledPromptOutcomes,
    ) -> Result<(), Refusal> {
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
    reporter: &'a dyn ScheduledPromptOutcomes,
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

impl Drop for ScheduledTurnGuard<'_> {
    fn drop(&mut self) {
        if !self.ended {
            self.finish(HelperTurnOutcome::Lost {
                reason: TurnLostReason::ProviderRetired,
            });
        }
    }
}

impl Attempt<'_> {
    async fn before_start<T>(
        &self,
        operation: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        if self.clock.monotonic_now() >= self.deadline {
            return Err(Error::OutcomeUnknown);
        }
        tokio::select! {
            biased;
            () = self.retired.cancelled() => Err(Error::OutcomeUnknown),
            result = timeout_at(self.clock, self.deadline, operation) => result.unwrap_or(Err(Error::OutcomeUnknown)),
        }
    }

    /// Why a thread that cannot have its tools now is not started: it has been closed meanwhile,
    /// or this Host can give no thread tools, or a later try can succeed.
    async fn refusal_without_tools(&self, error: &std::io::Error) -> Refusal {
        tracing::warn!(thread = self.thread, %error, "a scheduled thread cannot have its tools");
        if let Err(refusal) =
            require_schedulable(self.holder, self.thread, self.clock, self.deadline).await
        {
            return refusal;
        }
        if error.kind() == std::io::ErrorKind::Unsupported {
            Refusal::SessionBlocked
        } else {
            Refusal::SessionBusy
        }
    }

    async fn request(
        &self,
        connection: &mut Connection,
        op: Op,
        params: Value,
    ) -> Result<Value, Error> {
        self.before_start(connection.request_validated(self.schemas, op, params))
            .await
    }

    async fn read(&self, connection: &mut Connection) -> Read {
        let params = json!({"threadId":self.thread,"includeTurns":false});
        match self.request(connection, Op::ReadThread, params).await {
            Ok(response) => match thread_status(&response, self.thread) {
                Some(Status::Idle) => Read::Idle,
                Some(Status::Active) => Read::Active,
                Some(Status::NotLoaded) => Read::NotLoaded,
                Some(Status::Other) => Read::Other,
                None => Read::InvalidResponse,
            },
            Err(Error::Rejected { code }) => {
                if missing_not_loaded(code, connection.take_last_rejection().as_ref(), self.thread)
                {
                    Read::MissingNotLoaded
                } else {
                    Read::Rejected
                }
            }
            Err(_) => Read::TransportUnavailable,
        }
    }

    async fn submit(
        &self,
        connection: &mut Connection,
        mut machine: Machine,
        instruction: &str,
    ) -> Result<(), (Refusal, Held)> {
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
        let params = json!({"threadId":self.thread,"input":[{"type":"text","text":instruction}],"clientUserMessageId":message_id.to_string()});
        if self.retired.is_cancelled()
            || self.clock.monotonic_now() >= self.deadline
            || !machine.on_begin_submission()
        {
            return Err((Refusal::SessionBusy, Held::Restore));
        }
        // A TUI or wake can still race the idle check. Observe the ID Codex actually returns.
        self.reporter.mark_submission_started();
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
            Some(StartTurnDecision::AmbiguousAfterDispatch) | None => return Ok(()),
            Some(StartTurnDecision::TurnAccepted) => {}
        }
        if let Some(turn) = turn {
            let mut turn_guard = self
                .helper_turn_notifier
                .map(|notifier| ScheduledTurnGuard::start(notifier, self.clock, self.thread, turn));
            self.reporter
                .report(Outcome::TurnAccepted {
                    accepted_at: self.clock.utc_now(),
                })
                .await;
            match self.observe(connection, &mut machine, turn).await {
                Ok(()) => {
                    if let Some(guard) = turn_guard.as_mut() {
                        guard.finish(HelperTurnOutcome::Ended {
                            stop_reason: StopReason::EndTurn,
                            local_cause: None,
                        });
                    }
                    self.reporter.report(Outcome::TurnFinished {}).await;
                }
                Err(kind) => {
                    if let Some(guard) = turn_guard.as_mut() {
                        let outcome = match kind {
                            Failure::TurnStopped => HelperTurnOutcome::Ended {
                                stop_reason: StopReason::Cancelled,
                                local_cause: None,
                            },
                            Failure::ApprovalUnavailable | Failure::ApprovalUnanswered => {
                                HelperTurnOutcome::ApprovalUnavailable
                            }
                            Failure::SessionEnded => HelperTurnOutcome::Lost {
                                reason: TurnLostReason::ProviderRetired,
                            },
                            Failure::ProtocolViolation => HelperTurnOutcome::Lost {
                                reason: TurnLostReason::ProviderTurnFailed,
                            },
                        };
                        guard.finish(outcome);
                    }
                    if let Ok(summary) = native_failure_summary(kind).to_owned().try_into() {
                        self.reporter.report(Outcome::TurnFailed { summary }).await;
                    }
                }
            }
        }
        Ok(())
    }

    async fn observe(
        &self,
        connection: &mut Connection,
        machine: &mut Machine,
        turn: &str,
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
                            Ok(msg) => self.parse_message(msg, turn, &mut callback),
                            Err(_) => Event::ConnectionLostOrRetired,
                        }
                    } else if let Some(due) = next {
                        Event::ApprovalGraceElapsed(due.key.clone())
                    } else {
                        continue;
                    }
                }
                message = connection.next_message() => match message {
                    Ok(msg) => self.parse_message(msg, turn, &mut callback),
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
mod test_support {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    pub(super) fn backend(
        codex_home: std::path::PathBuf,
        socket: std::path::PathBuf,
        schemas: Arc<NativePayloadSchemas>,
    ) -> NativeControlBackend {
        let service = "01960000-0000-7000-8000-000000000003";
        let endpoint = json!({"serviceId":service,"endpointId":"codex-local"});
        let generation = json!({"serviceEpoch":service,"generation":1});
        let backend = NativeControlBackend {
            endpoint: serde_json::from_value(endpoint).unwrap(),
            gate: Default::default(),
            codex_home,
        };
        backend
            .gate
            .activate(
                serde_json::from_value(generation).unwrap(),
                socket,
                Some(schemas),
            )
            .unwrap();
        backend
    }

    pub(super) const BUSY: Outcome = Outcome::StartFailed {
        reason: StartFailureReason::SessionBusy,
    };

    #[derive(Default)]
    pub(super) struct Reports {
        pub(super) accepted: tokio::sync::Notify,
        marks: AtomicUsize,
        outcomes: Mutex<Vec<Outcome>>,
    }

    impl ScheduledPromptOutcomes for Reports {
        fn mark_submission_started(&self) {
            self.marks.fetch_add(1, Ordering::SeqCst);
        }
        fn report(&self, outcome: Outcome) -> BoxFuture<'_, ()> {
            if matches!(outcome, Outcome::TurnAccepted { .. }) {
                self.accepted.notify_one();
            }
            self.outcomes.lock().unwrap().push(outcome);
            Box::pin(std::future::ready(()))
        }
    }

    impl Reports {
        pub(super) fn check(&self, marks: usize, expected: &[Outcome]) {
            assert_eq!(self.marks.load(Ordering::SeqCst), marks);
            assert_eq!(*self.outcomes.lock().unwrap(), expected);
        }
    }

    pub(super) fn failed(message: &str) -> Outcome {
        Outcome::TurnFailed {
            summary: message.to_owned().try_into().unwrap(),
        }
    }
}

#[cfg(test)]
#[path = "native_scheduled_prompt_runner_test.rs"]
mod tests;

#[cfg(test)]
#[path = "native_scheduled_prompt_notifier_test.rs"]
mod notifier_tests;

#[cfg(test)]
#[path = "native_scheduled_prompt_runner_codex_app_server_test.rs"]
mod codex_app_server_tests;
