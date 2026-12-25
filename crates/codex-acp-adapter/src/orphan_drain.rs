//! Only a Router-started turn whose native reader was lost can leave a drain on reload.
use crate::{AcpSessionBinding, CodexApprovals, NativeRefusalLog, codex_approvals::TurnKey};
use serde_json::Value;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

pub(crate) struct DrainContext {
    pub approvals: CodexApprovals,
    pub tasks: TaskTracker,
    pub retired: CancellationToken,
}

impl DrainContext {
    pub(crate) fn on_busy(&self, session: AcpSessionBinding, resume: &Value) {
        let Some(turns) = resume.pointer("/thread/turns").and_then(Value::as_array) else {
            return;
        };
        let Some(turn) = turns
            .iter()
            .rev()
            .find(|turn| turn.get("status").and_then(Value::as_str) == Some("inProgress"))
            .and_then(|turn| turn.get("id"))
            .and_then(Value::as_str)
        else {
            return;
        };
        let key = TurnKey::new(session.generation(), session.session_id(), turn);
        if !self.approvals.claim_drain(&key) {
            return;
        }
        let approvals = self.approvals.clone();
        let retired = self.retired.clone();
        self.tasks.spawn(async move {
            let lost = tokio::select! {
                biased;
                ()=retired.cancelled()=>false,
                outcome=drain(session,&key)=>outcome.is_err(),
            };
            approvals.finish_drain(&key, lost);
        });
    }
}

async fn drain(
    session: AcpSessionBinding,
    key: &TurnKey,
) -> Result<(), codex_native_integration::NativeConnectionError> {
    let (mut connection, schemas) = session.into_connection();
    loop {
        let message = connection.next_message().await?;
        if !schemas.validates_server_message(&message)
            || message.pointer("/params/threadId").and_then(Value::as_str)
                != Some(key.thread.as_str())
        {
            continue;
        }
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            continue;
        };
        if method == "turn/completed"
            && message.pointer("/params/turn/id").and_then(Value::as_str) == Some(key.turn.as_str())
        {
            return Ok(());
        }
        if message
            .pointer("/params/turnId")
            .is_some_and(|turn| !turn.is_null() && turn.as_str() != Some(key.turn.as_str()))
        {
            continue;
        }
        if let Some(id) = message.get("id").filter(|id| !id.is_null())
            && let Some(params) = message.get("params")
        {
            NativeRefusalLog::from_callback(method, params).warn_before_reply(
                id,
                "The original Codex connection was lost",
                false,
            );
            connection
                .submit_callback_error(id.clone(), "The original Codex connection was lost")
                .await?;
        }
    }
}
