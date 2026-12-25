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
    NativeProtocolConnection as Connection,
};
use futures_util::future::BoxFuture;
use provider_session_machines::native_scheduled_prompt::{
    HeldBindingDisposition as Held, NativeEntryMode as Entry, NativeObservationEvent as Event,
    NativeReadObservation as Read, NativeRunFailureKind as Failure,
    NativeScheduleRunMachine as Machine, NativeStartRefusal as Refusal,
    NativeStartTurnObservation as Start, ObservationDecision as Decision, StartTurnDecision,
};
use router_clock::{ClockInstant, RuntimeClock, timeout_at};
use serde_json::{Value, json};
use session_event_model::PromptContent;
use tokio_util::sync::CancellationToken;
use workspace_model::s4b_schedule_wire::{ScheduleRunOutcome as Outcome, StartFailureReason};

use crate::{
    NativeControlBackend, UnmaterializedThreadHolder,
    native_thread_status::{
        NativeThreadStatus as Status, missing_not_loaded, resume_status, thread_status,
    },
    scheduled_prompt_outcomes::{
        ScheduledPromptOutcomes, ScheduledPromptTier, ScheduledPromptTierOutcome,
    },
    unmaterialized_thread_holder::HeldBindingCleanup,
};

const NATIVE_PRE_START_BUDGET: Duration = Duration::from_secs(30);

pub struct NativeScheduledPromptRunner {
    backend: NativeControlBackend,
    holder: Arc<UnmaterializedThreadHolder>,
    clock: Arc<dyn RuntimeClock>,
    active_threads: Mutex<BTreeSet<String>>,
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
        }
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
            generation: admission.generation(),
            approvals: self.holder.approvals(),
            thread: &thread,
            schemas: &schemas,
            clock: self.clock.as_ref(),
            reporter,
            retired: admission.retirement(),
            deadline,
        };
        attempt
            .before_start(async {
                self.holder
                    .restore_managed_bearer(&thread)
                    .await
                    .map_err(|_| Error::OutcomeUnknown)
            })
            .await
            .map_err(|_| Refusal::SessionBusy)?;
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
                let params = json!({"threadId":thread});
                let resume = attempt
                    .request(&mut connection, Op::ResumeThread, params)
                    .await;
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
    generation: &'a collaboration_protocol::CodexGeneration,
    approvals: &'a CodexApprovals,
    thread: &'a str,
    schemas: &'a NativePayloadSchemas,
    clock: &'a dyn RuntimeClock,
    reporter: &'a dyn ScheduledPromptOutcomes,
    retired: CancellationToken,
    deadline: ClockInstant,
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
            let reader = self
                .approvals
                .accept_turn(self.generation, self.thread, turn);
            self.reporter
                .report(Outcome::TurnAccepted {
                    accepted_at: self.clock.utc_now(),
                })
                .await;
            match self.observe(connection, &mut machine, turn, reader).await {
                Ok(()) => self.reporter.report(Outcome::TurnFinished {}).await,
                Err(kind) => {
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
                Event::Unrelated
            } else if msg.get("id").is_some() {
                Event::ServerCallback
            } else {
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
                        owner
                            .flush_replies(connection)
                            .await
                            .map_err(|_| Failure::SessionEnded)?;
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
#[path = "native_scheduled_prompt_runner_codex_app_server_test.rs"]
mod codex_app_server_tests;
