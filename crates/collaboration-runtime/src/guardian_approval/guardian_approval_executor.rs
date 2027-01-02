//! Deliver an explicit one-request approval on the generation which saw the denial.
use crate::{
    NativeGenerationGate, UnmaterializedThreadHolder,
    native_message_dispatch::observer,
    native_thread_status::{NativeThreadStatus as Status, missing_not_loaded, thread_status},
};
use codex_acp_adapter::{GuardianApprovalCommand, UnmaterializedBindingStore};
use codex_native_integration::{
    NativeConnectionError as Error, NativeInputSubmission, NativeOperation as Op,
    NativePayloadSchemas, NativeProtocolConnection as Connection,
};
use router_clock::RuntimeClock;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

pub fn start_guardian_executor(
    holder: &Arc<UnmaterializedThreadHolder>,
    gate: NativeGenerationGate,
    clock: Arc<dyn RuntimeClock>,
    shutdown: CancellationToken,
) -> Result<(), &'static str> {
    let (sender, mut commands) = tokio::sync::mpsc::unbounded_channel();
    holder.approvals().attach_guardian_dispatcher(sender)?;
    let tasks = holder.host_tasks();
    let weak = Arc::downgrade(holder);
    tasks.spawn(async move {
        loop {
            let command = tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                next = commands.recv() => match next {
                    Some(command) => command,
                    None => break,
                },
            };
            let Some(holder) = weak.upgrade() else { break; };
            let delivery = execute(&holder, &gate, clock.as_ref(), &command, shutdown.clone());
            let outcome = tokio::select! {
                biased;
                () = shutdown.cancelled() => Err(("shutdown", Error::OutcomeUnknown)),
                result = router_clock::timeout(clock.as_ref(), Duration::from_secs(60), delivery) =>
                    result.unwrap_or(Err(("deadline", Error::OutcomeUnknown))),
            };
            if let Err((stage,error))=outcome {
                tracing::warn!(thread_id=%command.thread_id,review_id=%command.review_id,stage,%error,"Guardian approval delivery incomplete");
            }
        }
    });
    Ok(())
}

type Delivery<T> = Result<T, (&'static str, Error)>;

async fn execute(
    holder: &UnmaterializedThreadHolder,
    gate: &NativeGenerationGate,
    clock: &dyn RuntimeClock,
    command: &GuardianApprovalCommand,
    shutdown: CancellationToken,
) -> Delivery<()> {
    let admission = gate
        .acquire()
        .map_err(|_| ("admission", Error::Unavailable))?;
    if admission.generation() != &command.generation {
        return Err(("stale generation", Error::Unavailable));
    }
    let schemas = admission
        .schemas()
        .filter(|s| {
            s.supports_server_messages() && s.supports_operation(Op::ApproveGuardianDeniedAction)
        })
        .ok_or(("schema", Error::Unavailable))?;
    let retired = admission.retirement();
    let deliver = async {
        let mut connection = Connection::connect(admission.backend_path())
            .await
            .map_err(|e| ("connect", e))?;
        let turn = GuardianDelivery {
            holder,
            clock,
            command,
            schemas: &schemas,
            connection: &mut connection,
        }
        .submit()
        .await?;
        if let Some(turn) = turn {
            let thread = command.thread_id.clone();
            if let Some(owner) =
                holder
                    .approvals()
                    .accept_turn(admission.generation(), &thread, &turn)
            {
                let retirement = retired.clone();
                holder.host_tasks().spawn(async move {
                    let observation = observer::observe(connection, &schemas, &thread, &turn, owner, retirement);
                    tokio::select! {
                        () = shutdown.cancelled() => {},
                        completion = observation => {
                            if completion.is_none() {
                                tracing::warn!(thread_id = %thread, turn_id = %turn, "Guardian follow-up lost its connection");
                            }
                        }
                    }
                });
            }
        }
        Ok(())
    };
    tokio::select! {biased;
        ()=retired.cancelled()=>Err(("retired",Error::OutcomeUnknown)),
        result=deliver=>result,
    }
}

struct GuardianDelivery<'a> {
    holder: &'a UnmaterializedThreadHolder,
    clock: &'a dyn RuntimeClock,
    command: &'a GuardianApprovalCommand,
    schemas: &'a NativePayloadSchemas,
    connection: &'a mut Connection,
}

impl GuardianDelivery<'_> {
    async fn request(&mut self, op: Op, params: Value) -> Delivery<Value> {
        self.connection
            .request_validated(self.schemas, op, params)
            .await
            .map_err(|e| (op.method_name(), e))
    }

    async fn status(&mut self) -> Delivery<Status> {
        let thread = &self.command.thread_id;
        match self
            .request(
                Op::ReadThread,
                json!({"threadId":thread,"includeTurns":false}),
            )
            .await
        {
            Ok(response) => {
                thread_status(&response, thread).ok_or(("thread/read", Error::Protocol))
            }
            Err((_, Error::Rejected { code }))
                if missing_not_loaded(
                    code,
                    self.connection.take_last_rejection().as_ref(),
                    thread,
                ) =>
            {
                Ok(Status::NotLoaded)
            }
            Err(error) => Err(error),
        }
    }

    async fn resume(
        &mut self,
        config: codex_acp_adapter::RouterThreadResumeConfig,
    ) -> Delivery<Status> {
        let thread = &self.command.thread_id;
        let response = self
            .request(
                Op::ResumeThread,
                observer::resume_params(thread, Some(config)),
            )
            .await?;
        thread_status(&response, thread).ok_or(("thread/resume", Error::Protocol))
    }

    async fn submit(&mut self) -> Delivery<Option<String>> {
        let thread = &self.command.thread_id;
        let status = self.status().await?;
        self.holder
            .restore_managed_bearer(thread)
            .await
            .map_err(|_| ("restore", Error::Unavailable))?;
        let config = self
            .holder
            .managed_thread_config(thread)
            .await
            .map_err(|_| ("profile", Error::Unavailable))?
            .ok_or(("unmanaged session", Error::Unavailable))?;
        let pending_resume = match status {
            Status::NotLoaded | Status::Idle => {
                if !matches!(self.resume(config).await?, Status::Active | Status::Idle) {
                    return Err(("resume status", Error::Protocol));
                }
                None
            }
            Status::Active => Some(config),
            Status::Other => return Err(("thread status", Error::Protocol)),
        };
        self.request(
            Op::ApproveGuardianDeniedAction,
            json!({"threadId":thread,"event":self.command.event}),
        )
        .await?;
        let text = format!(
            "The parent approved the previously denied action ({}). Proceed with that action now, requesting the same escalated permissions if it requires running outside the sandbox.",
            self.command.action_summary
        );
        let input = [json!({"type":"text","text":text})];
        let now = self.clock.utc_now();
        let seconds = u64::try_from(now.timestamp()).map_err(|_| ("clock", Error::InvalidInput))?;
        let id = uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            seconds,
            now.timestamp_subsec_nanos(),
        ))
        .to_string();
        match self.status().await? {
            Status::Active => {
                let params = json!({"threadId":thread,"limit":1,"sortDirection":"desc","itemsView":"notLoaded"});
                let turns = self.request(Op::ListTurns, params).await?;
                if let Some(active) = active_turn(&turns) {
                    let steer = json!({"threadId":thread,"expectedTurnId":active,"input":input,"clientUserMessageId":id});
                    match self.request(Op::SteerTurn, steer).await {
                        Ok(reply)
                            if reply.get("turnId").and_then(Value::as_str) == Some(active) =>
                        {
                            return Ok(None);
                        }
                        Ok(_) => return Err(("steer identity", Error::OutcomeUnknown)),
                        Err((_, Error::Rejected { .. })) => {}
                        Err(error) => return Err(error),
                    }
                }
                // A rejection alone is insufficient evidence that the turn ended.
                if self.status().await? != Status::Idle {
                    return Err(("steer race", Error::Unavailable));
                }
            }
            Status::Idle => {}
            Status::NotLoaded | Status::Other => {
                return Err(("after approval", Error::Unavailable));
            }
        }
        if let Some(config) = pending_resume
            && self.resume(config).await? != Status::Idle
        {
            return Err(("before start", Error::Unavailable));
        }
        let params = NativeInputSubmission {
            thread_id: thread,
            input: &input,
            client_user_message_id: Some(&id),
        }
        .start_parameters(true)
        .map_err(|e| ("input", e))?;
        let result = self.request(Op::StartTurn, params).await?;
        result
            .pointer("/turn/id")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .map(|id| Some(id.to_owned()))
            .ok_or(("start identity", Error::OutcomeUnknown))
    }
}

fn active_turn(response: &Value) -> Option<&str> {
    let turn = response.pointer("/data/0")?;
    if turn.get("status")?.as_str()? != "inProgress" {
        return None;
    }
    turn.get("id")?.as_str().filter(|id| !id.trim().is_empty())
}

#[cfg(test)]
#[path = "guardian_approval_executor_test.rs"]
mod tests;
