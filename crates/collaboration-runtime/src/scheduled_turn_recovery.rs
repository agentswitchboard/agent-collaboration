//! A restart can lose the socket after Central has acknowledged acceptance.
//! Read the exact turn again without ever submitting another input.
use super::{
    Connection, Duration, NativeScheduledPromptRunner, Op, Outcome, ScheduledPromptOutcomes, Value,
    json,
};
use crate::native_message_dispatch::observer;
use workspace_model::s4b_schedule_wire::RunTimeoutSeconds;

const VERIFY_TIMEOUT: &str = "could not verify scheduled Codex turn before deadline after restart";
enum Readback {
    Finished,
    Failed(&'static str),
    Running,
}

impl NativeScheduledPromptRunner {
    async fn read_back(&self, thread: &str, turn: &str) -> Option<Readback> {
        let target = collaboration_protocol::SessionRef {
            endpoint: self.servers.shared().endpoint.clone(),
            session_id: thread.to_owned().try_into().ok()?,
        };
        let backend = self
            .servers
            .for_session(&target, crate::CodexBackendUse::Observe)
            .await
            .ok()?;
        let admission = backend.gate.acquire().ok()?;
        let schemas = admission.schemas()?;
        let retired = admission.retirement();
        let observation = async {
            let mut connection = Connection::connect(admission.backend_path()).await.ok()?;
            let response = connection
                .request_validated(
                    &schemas,
                    Op::ReadThread,
                    json!({"threadId":thread,"includeTurns":true}),
                )
                .await
                .ok()?;
            match Self::status(&response, thread, turn, true)? {
                Readback::Running => {}
                terminal => return Some(terminal),
            }
            // Subscribe on the same socket. The resume snapshot covers completion between
            // the initial read and subscription. Never issue a second turn/start.
            self.holder.restore_managed_bearer(thread).await.ok()?;
            let config = self.holder.managed_thread_config(thread).await.ok()?;
            let response = connection
                .request_validated(
                    &schemas,
                    Op::ResumeThread,
                    observer::resume_params(thread, config),
                )
                .await
                .ok()?;
            match Self::status(&response, thread, turn, false)? {
                Readback::Running => {}
                terminal => return Some(terminal),
            }
            let owner =
                self.holder
                    .approvals()
                    .accept_turn(admission.generation(), thread, turn)?;
            let completed =
                observer::observe(connection, &schemas, thread, turn, owner, retired.clone())
                    .await?;
            Self::turn_result(&completed)
        };
        tokio::select! {
            biased;
            () = retired.cancelled() => None,
            outcome = observation => outcome,
        }
    }
    fn status(response: &Value, thread: &str, turn: &str, full_history: bool) -> Option<Readback> {
        if response.pointer("/thread/id")?.as_str()? != thread {
            return None;
        }
        let turns = response.pointer("/thread/turns")?.as_array()?;
        let mut found = None;
        for entry in turns {
            if entry.get("id")?.as_str()? == turn {
                found = Some(entry);
                break;
            }
        }
        let Some(entry) = found else {
            return full_history.then_some(Readback::Failed(
                "Scheduled Codex turn missing after restart",
            ));
        };
        Self::turn_result(entry)
    }
    fn turn_result(entry: &Value) -> Option<Readback> {
        match entry.get("status").and_then(Value::as_str) {
            Some("completed") => Some(Readback::Finished),
            Some("failed") => Some(Readback::Failed("Scheduled Codex turn failed")),
            Some("interrupted" | "cancelled" | "canceled") => {
                Some(Readback::Failed("Scheduled Codex turn interrupted"))
            }
            Some("inProgress") => Some(Readback::Running),
            _ => None,
        }
    }
    pub(super) async fn recover_turn(
        &self,
        thread: &str,
        turn: &str,
        deadline: Option<i64>,
        reporter: &dyn ScheduledPromptOutcomes,
    ) {
        let clock = self.clock.as_ref();
        let deadline = deadline.unwrap_or_else(|| {
            clock
                .utc_now()
                .timestamp_millis()
                .saturating_add(i64::from(RunTimeoutSeconds::DEFAULT.seconds()) * 1000)
        });
        let mut failure = VERIFY_TIMEOUT;
        loop {
            let remaining = deadline.saturating_sub(clock.utc_now().timestamp_millis());
            if remaining <= 0 {
                break;
            }
            let budget = Duration::from_millis(remaining.unsigned_abs());
            match router_clock::timeout(clock, budget, self.read_back(thread, turn)).await {
                Ok(Some(Readback::Finished)) => {
                    reporter.report(Outcome::TurnFinished {}).await;
                    return;
                }
                Ok(Some(Readback::Failed(reason))) => {
                    failure = reason;
                    break;
                }
                Ok(Some(Readback::Running)) => {
                    failure = "Scheduled Codex turn still running at deadline after restart"
                }
                Ok(None) => failure = VERIFY_TIMEOUT,
                Err(_) => {
                    failure = VERIFY_TIMEOUT;
                    break;
                }
            }
            let remaining = deadline.saturating_sub(clock.utc_now().timestamp_millis());
            if remaining <= 0 {
                break;
            }
            let pause = Duration::from_secs(5).min(Duration::from_millis(remaining.unsigned_abs()));
            clock.sleep_until(clock.monotonic_now().after(pause)).await;
        }
        if let Ok(summary) = failure.to_owned().try_into() {
            reporter.report(Outcome::TurnFailed { summary }).await;
        }
    }
}
