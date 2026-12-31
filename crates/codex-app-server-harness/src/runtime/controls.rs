//! Out-of-turn operations always open a separate socket. A side question owns
//! only its read-only child and never borrows the parent's approval lease.
use crate::{
    CodexServerRequest, ConnectionInputs,
    lifecycle::server_requests::refusal,
    session::connection::{Connection, Failure, open_parameters},
};
use router_clock::timeout;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use switchboard_harness_contracts::{ForkOpening, ForkReply, HarnessSessionId, RequestFuture};
use switchboard_session_payloads::side_question::{
    SideQuestionFailureReason as Reason, SideQuestionReply as Reply,
};
use tokio_util::sync::CancellationToken;
use vendor_protocol::codex::{
    CodexRequest, CollaborationModeListParams, ThreadArchiveParams, ThreadForkParams,
    ThreadUnsubscribeParams, TurnInterruptParams, TurnStartParams,
};

type ForkHook = Box<dyn FnOnce(String) -> RequestFuture<'static, bool> + Send>;
const OPEN_BUDGET: Duration = Duration::from_secs(60);
const CLEANUP_BUDGET: Duration = Duration::from_secs(10);

pub struct CodexRuntimeControls {
    inputs: Arc<ConnectionInputs>,
}

impl CodexRuntimeControls {
    pub fn new(inputs: ConnectionInputs) -> Self {
        Self {
            inputs: Arc::new(inputs),
        }
    }

    pub fn fork_session(&self, opening: ForkOpening) -> RequestFuture<'_, ForkReply> {
        Box::pin(async move {
            if opening.cut_message_id.is_some() {
                return ForkReply::Unsupported;
            }
            let Ok(mut params) = open_parameters(&opening.setup, &self.inputs).await else {
                return ForkReply::NotAsked;
            };
            let Some(fields) = params.as_object_mut() else {
                return ForkReply::NotAsked;
            };
            fields.insert("threadId".into(), json!(opening.parent.0));
            fields.insert("excludeTurns".into(), json!(true));
            fields.insert("ephemeral".into(), json!(false));
            let Ok(Ok(mut link)) = timeout(
                self.inputs.clock.as_ref(),
                OPEN_BUDGET,
                self.open_fork(&opening.parent),
            )
            .await
            else {
                return ForkReply::NotAsked;
            };
            match link.request::<ThreadForkParams>(params).await {
                Ok(result) => match settle_fork(&mut link, &opening.parent, &result) {
                    Ok(child) => ForkReply::Created(child),
                    Err(_) => ForkReply::Lost,
                },
                Err(Failure::Refused(..) | Failure::NotFound) => ForkReply::Refused,
                Err(_) => ForkReply::Lost,
            }
        })
    }

    async fn open_fork(&self, source: &HarnessSessionId) -> Result<Connection, Failure> {
        Connection::open(
            self.inputs.clone(),
            CodexServerRequest::Fork {
                source: source.clone(),
            },
        )
        .await
    }

    pub fn discard_fork(&self, id: String) -> RequestFuture<'_, bool> {
        self.archive(id, false)
    }

    pub fn delete_ephemeral_fork(&self, id: String) -> RequestFuture<'_, bool> {
        self.archive(id, true)
    }

    fn archive(&self, id: String, ephemeral: bool) -> RequestFuture<'_, bool> {
        Box::pin(async move {
            timeout(self.inputs.clock.as_ref(), OPEN_BUDGET, async {
                let Ok(mut link) = Connection::open(
                    self.inputs.clone(),
                    CodexServerRequest::Existing(HarnessSessionId(id.clone())),
                )
                .await
                else {
                    return false;
                };
                let result = link
                    .request::<ThreadArchiveParams>(json!({"threadId":id}))
                    .await;
                result.is_ok() || (ephemeral && absent(&result, &id))
            })
            .await
            .unwrap_or(false)
        })
    }

    pub fn run_ephemeral_side_question(
        &self,
        opening: ForkOpening,
        question: String,
        budget: Duration,
        cancel: CancellationToken,
        on_forked: ForkHook,
        on_deleted: ForkHook,
    ) -> RequestFuture<'_, Reply> {
        Box::pin(async move {
            let clock = self.inputs.clock.as_ref();
            let deadline = clock.monotonic_now().after(budget);
            let failed = |reason| Reply::Failed { reason };
            let mut link = tokio::select! {
                biased;
                () = cancel.cancelled() => return failed(Reason::Cancelled),
                () = clock.sleep_until(deadline) => return failed(Reason::TimedOut),
                opened = self.open_fork(&opening.parent) => match opened {
                    Ok(link) => link,
                    Err(_) => return failed(Reason::ProviderFailed),
                }
            };
            let params = json!({
                "threadId": opening.parent.0, "cwd": opening.setup.cwd,
                "approvalPolicy": "never", "sandbox": "read-only",
                "ephemeral": true, "excludeTurns": true
            });
            // Once a fork is sent, keep listening for its id even if cancelled.
            // It is the only address we can use to dispose of the child.
            let result = match router_clock::timeout_at(
                clock,
                deadline,
                side_call::<ThreadForkParams>(&mut link, None, params),
            )
            .await
            {
                Ok(Ok(result)) => result,
                Ok(Err(_)) => return failed(Reason::ProviderFailed),
                Err(_) => return failed(Reason::TimedOut),
            };
            let Ok(child) = settle_fork(&mut link, &opening.parent, &result) else {
                return failed(Reason::EndedUnknown);
            };
            let mut turn = None;
            let model = result
                .get("model")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty());
            let ephemeral =
                result.pointer("/thread/ephemeral").and_then(Value::as_bool) == Some(true);
            let read_only = result.pointer("/sandbox/type").and_then(Value::as_str)
                == Some("readOnly")
                && result.get("approvalPolicy").and_then(Value::as_str) == Some("never");
            // Register even an unusable child so cleanup can be retried after a lost response.
            let answer = if !on_forked(child.0.clone()).await {
                failed(Reason::EndedUnknown)
            } else if !ephemeral || !read_only {
                failed(Reason::ProviderFailed)
            } else {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => failed(Reason::Cancelled),
                    () = clock.sleep_until(deadline) => failed(Reason::TimedOut),
                    result = ask(&mut link, &child.0, model, question, &mut turn) => match result {
                        Ok(Some(text)) => Reply::Answered { text },
                        Ok(None) | Err(Failure::Refused(..)) => failed(Reason::ProviderFailed),
                        Err(_) => failed(Reason::EndedUnknown),
                    }
                }
            };
            let removed = timeout(
                clock,
                CLEANUP_BUDGET,
                cleanup(&mut link, &child.0, turn.as_deref(), ephemeral),
            )
            .await
            .unwrap_or(false);
            // A dropped confirmation must leave the durable row for recovery.
            if !(removed && on_deleted(child.0).await) && matches!(answer, Reply::Answered { .. }) {
                return failed(Reason::EndedUnknown);
            }
            answer
        })
    }
}

fn settle_fork(
    link: &mut Connection,
    parent: &HarnessSessionId,
    result: &Value,
) -> Result<HarnessSessionId, Failure> {
    let id = result
        .pointer("/thread/id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && *id != parent.0)
        .ok_or(Failure::Invalid)?;
    let child = HarnessSessionId(id.into());
    link.server
        .claim
        .take()
        .ok_or(Failure::Invalid)?
        .settle(&child);
    Ok(child)
}

// Only the read-only child's own callbacks are declined on this connection.
async fn submit<R: CodexRequest>(link: &mut Connection, params: Value) -> Result<String, Failure> {
    let request: R = serde_json::from_str(&params.to_string()).map_err(|_| Failure::Invalid)?;
    let id = (link.inputs.next_id)().to_string();
    link.send(json!({"method": R::METHOD, "id":id, "params":request}))
        .await?;
    Ok(id)
}

async fn receive(link: &mut Connection, expected_thread: Option<&str>) -> Result<Value, Failure> {
    loop {
        let (_, frame) = match link.pop_buffered() {
            Some(buffered) => buffered,
            None => link.read().await?,
        };
        let (Some(method), Some(id)) =
            (frame.get("method").and_then(Value::as_str), frame.get("id"))
        else {
            return Ok(frame);
        };
        if expected_thread.is_none()
            || frame.pointer("/params/threadId").and_then(Value::as_str) != expected_thread
        {
            continue;
        }
        let result = refusal(method);
        let reply = if result.is_null() {
            json!({"id":id,"error":{"code":-32601,"message":"Unsupported request on a read-only fork"}})
        } else {
            json!({"id":id,"result":result})
        };
        link.send(reply).await?;
    }
}

fn response(mut frame: Value) -> Result<Value, Failure> {
    if let Some(error) = frame.get("error") {
        return Err(Failure::Refused(
            error
                .get("code")
                .and_then(Value::as_i64)
                .ok_or(Failure::Invalid)?,
            error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .into(),
        ));
    }
    frame
        .get_mut("result")
        .map(Value::take)
        .ok_or(Failure::Invalid)
}

async fn side_call<R: CodexRequest>(
    link: &mut Connection,
    expected_thread: Option<&str>,
    params: Value,
) -> Result<Value, Failure> {
    let id = submit::<R>(link, params).await?;
    loop {
        let frame = receive(link, expected_thread).await?;
        if frame.get("id").and_then(Value::as_str) == Some(&id) {
            return response(frame);
        }
    }
}

async fn ask(
    link: &mut Connection,
    child: &str,
    model: Option<&str>,
    question: String,
    turn: &mut Option<String>,
) -> Result<Option<String>, Failure> {
    let mut params =
        json!({"threadId":child, "input":[{"type":"text","text":question,"text_elements":[]}]});
    if let Some(model) = model
        && let Ok(list) =
            side_call::<CollaborationModeListParams>(link, Some(child), json!({})).await
        && list
            .get("data")
            .and_then(Value::as_array)
            .is_some_and(|rows| {
                rows.iter()
                    .any(|row| row.get("mode").and_then(Value::as_str) == Some("plan"))
            })
        && let Some(fields) = params.as_object_mut()
    {
        fields.insert("collaborationMode".into(),json!({
            "mode":"plan","settings":{"model":model,"reasoning_effort":null,"developer_instructions":null}
        }));
    }
    let request = submit::<TurnStartParams>(link, params).await?;
    let mut answer = None;
    loop {
        let frame = receive(link, Some(child)).await?;
        if frame.get("id").and_then(Value::as_str) == Some(&request) {
            let result = response(frame)?;
            record_turn(turn, &result)?;
            continue;
        }
        let Some(params) = frame
            .get("params")
            .filter(|v| v.get("threadId").and_then(Value::as_str) == Some(child))
        else {
            continue;
        };
        match frame.get("method").and_then(Value::as_str) {
            Some("turn/started") => record_turn(turn, params)?,
            Some("item/completed")
                if turn.is_some()
                    && params.get("turnId").and_then(Value::as_str) == turn.as_deref() =>
            {
                if let Some(text) = params.get("item").and_then(agent_text) {
                    answer = Some(text);
                }
            }
            Some("turn/completed")
                if turn.is_some()
                    && params.pointer("/turn/id").and_then(Value::as_str) == turn.as_deref() =>
            {
                *turn = None;
                if params.pointer("/turn/status").and_then(Value::as_str) != Some("completed") {
                    return Ok(None);
                }
                return Ok(params
                    .pointer("/turn/items")
                    .and_then(Value::as_array)
                    .and_then(|items| items.iter().rev().find_map(agent_text))
                    .or(answer));
            }
            _ => {}
        }
    }
}

fn record_turn(turn: &mut Option<String>, params: &Value) -> Result<(), Failure> {
    let id = params
        .pointer("/turn/id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or(Failure::Invalid)?;
    if turn.as_deref().is_some_and(|prior| prior != id) {
        return Err(Failure::Invalid);
    }
    *turn = Some(id.into());
    Ok(())
}

fn agent_text(item: &Value) -> Option<String> {
    if item.get("type").and_then(Value::as_str) != Some("agentMessage") {
        return None;
    }
    item.get("text")?
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn absent(result: &Result<Value, Failure>, child: &str) -> bool {
    matches!(result, Err(Failure::NotFound))
        || matches!(result, Err(Failure::Refused(-32600, reason))
            if reason.strip_prefix("no rollout found for thread id ") == Some(child)
                || reason.strip_prefix("thread not found: ") == Some(child))
}

async fn cleanup(link: &mut Connection, child: &str, turn: Option<&str>, ephemeral: bool) -> bool {
    if let Some(turn) = turn {
        let _ = submit::<TurnInterruptParams>(link, json!({"threadId":child,"turnId":turn})).await;
    }
    let params = json!({"threadId":child});
    let _ = submit::<ThreadUnsubscribeParams>(link, params.clone()).await;
    let result = side_call::<ThreadArchiveParams>(link, Some(child), params).await;
    result.is_ok() || (ephemeral && absent(&result, child))
}

#[cfg(test)]
#[path = "controls_test.rs"]
mod tests;
