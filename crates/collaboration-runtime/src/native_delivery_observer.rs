//! Keep the subscribed delivery socket alive for the turn whose input we submitted.
use codex_acp_adapter::UnmaterializedBindingStore;
use codex_native_integration::{NativePayloadSchemas, NativeProtocolConnection};
use collaboration_protocol::{NativeInputOperation, NativeSendAcceptance, NativeSendReceipt};
use serde_json::Value;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub(crate) fn track_start(
    holder: &crate::UnmaterializedThreadHolder,
    receipt: &NativeSendReceipt,
    connection: NativeProtocolConnection,
    schemas: Arc<NativePayloadSchemas>,
    retired: CancellationToken,
) {
    if !schemas.supports_server_messages() {
        return;
    }
    let NativeSendAcceptance::NativeInputAccepted {
        operation: NativeInputOperation::TurnStart,
        turn_id,
        ..
    } = &receipt.acceptance
    else {
        return;
    };
    let thread = String::from(receipt.target.session_id.clone());
    let turn = String::from(turn_id.clone());
    let Some(owner) = holder
        .approvals()
        .accept_turn(&receipt.generation, &thread, &turn)
    else {
        // Another reader already owns this turn.
        return;
    };
    let rescan = (!schemas.supports_operation(codex_native_integration::NativeOperation::QueueAdd))
        .then(|| holder.wake_rescan.clone());
    holder.host_tasks().spawn(async move {
        if observe(connection, &schemas, &thread, &turn, owner, retired)
            .await
            .is_some()
            && let Some(rescan) = rescan
        {
            rescan.notify_one();
        }
    });
}

pub(crate) fn resume_params(
    thread: &str,
    config: Option<codex_acp_adapter::RouterThreadResumeConfig>,
) -> Value {
    let mut params = serde_json::Map::new();
    params.insert("threadId".into(), Value::String(thread.to_owned()));
    if let Some(config) = config {
        codex_native_integration::set_router_approvals_reviewer(&mut params);
        if let Some(permissions) = config.permissions {
            params.insert("permissions".into(), Value::String(permissions));
        }
        if !config.config.is_empty() {
            params.insert("config".into(), Value::Object(config.config));
        }
    }
    Value::Object(params)
}

pub(crate) async fn observe(
    mut connection: NativeProtocolConnection,
    schemas: &NativePayloadSchemas,
    thread: &str,
    turn: &str,
    mut owner: codex_acp_adapter::CodexTurn,
    retired: CancellationToken,
) -> Option<Value> {
    let completion = tokio::select! {
        biased;
        ()=retired.cancelled()=>None,
        message=read_completion(&mut connection,schemas,thread,turn,&mut owner)=>message,
    };
    if completion.is_none() {
        owner.connection_lost();
    }
    completion
}

async fn read_completion(
    connection: &mut NativeProtocolConnection,
    schemas: &NativePayloadSchemas,
    thread: &str,
    turn: &str,
    owner: &mut codex_acp_adapter::CodexTurn,
) -> Option<Value> {
    loop {
        let mut message = tokio::select! {
            biased;
            Some(reply) = owner.next_reply() => {
                reply.write(connection).await.ok()?;
                continue;
            }
            message = connection.next_message() => message.ok()?,
        };
        if message.get("id").is_some_and(Value::is_null)
            && let Some(object) = message.as_object_mut()
        {
            object.remove("id");
        }
        if codex_acp_adapter::CodexTurn::observe_guardian_review(Some(owner), &message) {
            continue;
        }
        if !schemas.validates_server_message(&message)
            || message.pointer("/params/threadId").and_then(Value::as_str) != Some(thread)
        {
            continue;
        }
        if message.get("id").is_none() {
            owner.observe_file_change(&message);
            match message.get("method").and_then(Value::as_str) {
                Some("turn/completed")
                    if message.pointer("/params/turn/id").and_then(Value::as_str) == Some(turn) =>
                {
                    owner.completed();
                    if owner.flush_replies(connection).await.is_err() {
                        tracing::warn!("Could not flush Codex delivery replies");
                    }
                    return message.pointer("/params/turn").cloned();
                }
                Some("serverRequest/resolved") => {}
                _ => continue,
            }
        }
        if let Some(reply) = owner.handle_callback(&message) {
            reply.write(connection).await.ok()?;
        }
    }
}
