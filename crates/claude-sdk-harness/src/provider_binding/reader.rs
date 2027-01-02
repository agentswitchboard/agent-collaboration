use super::{
    DispatchAuthorization, DispatchResult, EventRefusal, HeldSession, MacWaitCause, Method, Notice,
    Owner, PromptCompletion, ProviderSettingsUpdate, SessionEvent, SessionLifecycleFact,
    SessionLifecyclePort, SessionObservation, StopReason, StreamTurn, TransportRun, TurnId, Uuid,
    Value, WireOutcome, WorkReply, dispatch, locked,
};
use crate::protocol::{
    BridgeError, Notification, Reply, sanitized_detail, warn_bridge, wire_failure,
};
use serde::Deserialize;
use session_event_model::{
    OfferedCommand, ProviderOffers, ProviderSkill, ProviderSkillScope, SkillInvocationName,
    SkillView, TurnOutcome,
};
use switchboard_harness_contracts::{ObservedRunActivity, ProviderWireFailureKind};
use switchboard_harness_shared_mechanics::CarrierReceiver;

pub(super) fn skills(data: &Value) -> Option<ProviderOffers> {
    let names = data.get("skills")?.as_array()?;
    let commands = data
        .get("commands")
        .or_else(|| data.get("slashCommands"))
        .and_then(Value::as_array);
    let offered_commands: Vec<_> = commands
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let name = c.as_str().or_else(|| c.get("name")?.as_str())?;
            Some(OfferedCommand {
                name: name.into(),
                description: c
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
                input_hint: c
                    .get("argumentHint")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(String::from),
            })
        })
        .collect();
    let skills = names
        .iter()
        .filter_map(|n| {
            let name = n.as_str()?;
            let invocation_name = SkillInvocationName::new(name).ok()?;
            let description = offered_commands
                .iter()
                .find(|c| c.name == name)
                .map(|c| c.description.clone())
                .unwrap_or_default();
            Some(ProviderSkill {
                invocation_name,
                description,
                scope: ProviderSkillScope::System,
            })
        })
        .collect();
    Some(ProviderOffers {
        skills: SkillView::Available {
            skills,
            errors: vec![],
        },
        offered_commands,
    })
}

#[derive(Deserialize)]
struct SdkResult<'a> {
    is_error: Option<bool>,
    subtype: Option<&'a str>,
    stop_reason: Option<&'a str>,
    terminal_reason: Option<&'a str>,
    api_error_status: Option<i64>,
    result: Option<&'a str>,
    #[serde(borrow)]
    errors: Option<Vec<&'a str>>,
}

fn prompt_result(
    authorization: DispatchAuthorization,
    data: &Value,
    observed_work: bool,
) -> DispatchResult {
    let Ok(result) = SdkResult::deserialize(data) else {
        warn_bridge("invalid_result", "Malformed Claude result fields");
        return DispatchResult::PromptFinished {
            authorization,
            outcome: WireOutcome::Unknown,
        };
    };
    let terminal = result.terminal_reason;
    let status = result.api_error_status;
    let error_text = result
        .errors
        .iter()
        .flatten()
        .copied()
        .chain(result.result.filter(|_| result.is_error == Some(true)))
        .find(|text| !text.trim().is_empty());
    let rejected = |kind, code, error: &str| {
        let detail = format!(
            "terminal_reason={} api_error_status={status:?} errors={}",
            sanitized_detail(terminal.unwrap_or("unspecified"), 64),
            sanitized_detail(error, 384),
        );
        DispatchResult::PromptFailed {
            authorization: authorization.clone(),
            failure: wire_failure(kind, code, &detail),
        }
    };
    // Both interrupt paths report is_error=true even though the turn has ended.
    let stop_reason = match result.stop_reason {
        Some("cancelled") => StopReason::Cancelled,
        _ if matches!(terminal, Some("aborted_streaming" | "aborted_tools")) => {
            StopReason::Cancelled
        }
        _ if status == Some(401) || terminal == Some("authentication_failed") => {
            return rejected(
                if observed_work {
                    ProviderWireFailureKind::Rejected
                } else {
                    ProviderWireFailureKind::AuthenticationRequired
                },
                -32001,
                error_text.unwrap_or("sign in required"),
            );
        }
        _ if status == Some(429) => {
            return rejected(
                if observed_work {
                    ProviderWireFailureKind::Rejected
                } else {
                    ProviderWireFailureKind::QuotaExhausted
                },
                429,
                error_text.unwrap_or("rate limit exceeded"),
            );
        }
        _ if result.subtype == Some("error_max_turns") || terminal == Some("max_turns") => {
            StopReason::MaxTurnRequests
        }
        Some("refusal") => StopReason::Refusal,
        _ if result.is_error != Some(false)
            || result.subtype.is_some_and(|s| s.starts_with("error_"))
            || terminal == Some("api_error")
            || status.is_some_and(|s| s >= 400) =>
        {
            if let Some(error) = error_text {
                return rejected(ProviderWireFailureKind::Rejected, -32000, error);
            }
            warn_bridge(
                "outcome_unknown",
                "No confirmed Claude result or explicit failure",
            );
            return DispatchResult::PromptFinished {
                authorization,
                outcome: WireOutcome::Unknown,
            };
        }
        Some("max_tokens") => StopReason::MaxTokens,
        Some("end_turn") | None => StopReason::EndTurn,
        Some(other) => StopReason::Unknown(other.to_owned()),
    };
    DispatchResult::PromptFinished {
        authorization,
        outcome: WireOutcome::Confirmed(PromptCompletion {
            turn_usage: data
                .get("usage")
                .and_then(Value::as_object)
                .map(|usage| switchboard_harness_contracts::TurnTokenUsage {
                    input_tokens: usage.get("input_tokens").and_then(Value::as_u64),
                    cached_read_tokens: usage
                        .get("cache_read_input_tokens")
                        .and_then(Value::as_u64),
                    cache_write_tokens: usage
                        .get("cache_creation_input_tokens")
                        .and_then(Value::as_u64),
                    output_tokens: usage.get("output_tokens").and_then(Value::as_u64),
                })
                .map(Box::new),
            stop_reason,
            local_cause: None,
            response: result.result.unwrap_or_default().to_owned(),
        }),
    }
}

fn observed_work(note: &Notification) -> bool {
    let data = &note.params;
    if data
        .get("parent_tool_use_id")
        .is_some_and(|id| !id.is_null())
        || data.get("agent_id").is_some_and(|id| !id.is_null())
        || data
            .pointer("/origin/kind")
            .and_then(Value::as_str)
            .is_some_and(|origin| origin != "human")
    {
        return false;
    }
    let content = data.pointer("/message/content");
    match note.method {
        Notice::Assistant => {
            // API error placeholders are not answers or evidence of execution.
            if data
                .pointer("/message/model")
                .and_then(Value::as_str)
                .is_some_and(|model| !crate::settings_catalog::is_model_name(model))
            {
                return false;
            }
            content.is_some_and(|value| {
                value.as_str().is_some_and(|text| !text.is_empty())
                    || value.as_array().is_some_and(|blocks| !blocks.is_empty())
            })
        }
        Notice::User => content.and_then(Value::as_array).is_some_and(|blocks| {
            blocks
                .iter()
                .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
        }),
        Notice::Progress => data.get("task_id").is_none_or(Value::is_null),
        Notice::Partial => {
            data.pointer("/event/delta").is_some()
                || data
                    .pointer("/event/content_block/type")
                    .and_then(Value::as_str)
                    == Some("tool_use")
        }
        Notice::Init
        | Notice::ConversationReset
        | Notice::Replay
        | Notice::StateChanged
        | Notice::Result
        | Notice::Task
        | Notice::Compact
        | Notice::Commands
        | Notice::RateLimit
        | Notice::Approval
        | Notice::Question
        | Notice::Withdrawn
        | Notice::Unauthorized
        | Notice::ForkCreated
        | Notice::ForkDeleted
        | Notice::Ended => false,
    }
}

fn credits_prompt(data: &Value, input: &Value) -> bool {
    let foreground = data.get("origin").is_none_or(Value::is_null)
        || data.pointer("/origin/kind").and_then(Value::as_str) == Some("human");
    let id = data.get("user_message_uuid");
    let ids = data.get("user_message_uuids");
    id == Some(input)
        || ids
            .and_then(Value::as_array)
            .is_some_and(|list| list.contains(input))
        || (foreground && id.is_none() && ids.is_none())
}

fn matching_prompt(route: &super::Route, data: &Value) -> Option<DispatchAuthorization> {
    route.pending.iter().find_map(|(key, work)| {
        let input = work.params.get("messageUuid")?;
        (matches!(work.method, Method::Prompt) && credits_prompt(data, input)).then(|| key.clone())
    })
}

async fn complete(
    owner: &Owner,
    run: TransportRun,
    data: &Value,
    result_events: Option<&SessionLifecyclePort>,
) -> Result<(), EventRefusal> {
    let (key, last_prompt) = {
        let state = locked(&owner.state);
        let route = state.routes.get(&run).ok_or(EventRefusal::Retired)?;
        let Some(key) = matching_prompt(route, data) else {
            return Ok(());
        };
        let last = !route
            .pending
            .iter()
            .any(|(other, work)| other != &key && matches!(work.method, Method::Prompt));
        (key, last)
    };
    // Claude can stay running for background agents. Enqueue foreground idle
    // before the reply releases the caller. Retirement still owns the pending
    // reply if sending this fact is cancelled.
    if let Some(events) = result_events
        && last_prompt
        && data
            .get("queued_turn_count")
            .is_none_or(|count| count.as_u64() == Some(0))
    {
        events
            .send(SessionLifecycleFact::ObservedActivity {
                run: run.generation,
                activity: ObservedRunActivity::Idle,
            })
            .await?;
    }
    let mut state = locked(&owner.state);
    if let Some(work) = state
        .routes
        .get_mut(&run)
        .and_then(|route| route.pending.remove(&key))
    {
        work.reply.send(WorkReply::Dispatch(prompt_result(
            key,
            data,
            work.observed_work,
        )));
    }
    Ok(())
}

fn admit(owner: &Owner, run: TransportRun, n: &Notification) -> bool {
    let state = locked(&owner.state);
    let Some(r) = state.routes.get(&run) else {
        return false;
    };
    let scope = r
        .scope
        .as_ref()
        .filter(|(t, _, _)| Some(t.turn) == state.ledger.current_turn(run))
        .and_then(|(_, s, _)| s.clone());
    let writer = r.writer.clone();
    drop(state);
    if let Some(attachment) = (owner.config.approvals)() {
        return attachment.admit(run, scope, &writer, n);
    }
    let Some(request_id) = n.params.get("requestId").and_then(Value::as_str) else {
        return false;
    };
    writer.submit(Method::ApprovalResponse,serde_json::json!({"requestId":request_id,"decision":{"behavior":"deny","message":"Approval custody unavailable"}})).is_ok()
}
async fn publish(
    owner: &Owner,
    run: TransportRun,
    n: Notification,
    session: &mut HeldSession,
    events: &SessionLifecyclePort,
    own_turn: &mut Option<TurnId>,
) -> Result<(), EventRefusal> {
    let generation = run.generation;
    if n.method == Notice::ConversationReset {
        if let Some(new_provider_session_id) = n.reset_target() {
            events
                .send(SessionLifecycleFact::ConversationReset {
                    run: generation,
                    new_provider_session_id,
                })
                .await?;
        }
        return Ok(());
    }
    if n.method == Notice::StateChanged {
        let activity = match n.params.get("state").and_then(Value::as_str) {
            Some("idle") => ObservedRunActivity::Idle,
            Some("running" | "requires_action") => ObservedRunActivity::Running,
            _ => {
                warn_bridge("invalid_state", "Missing or unrecognized session activity");
                return Ok(());
            }
        };
        // A background-only running transition must not block a new foreground prompt.
        if activity == ObservedRunActivity::Running
            && !locked(&owner.state).routes.get(&run).is_some_and(|route| {
                route
                    .pending
                    .values()
                    .any(|work| matches!(work.method, Method::Prompt))
            })
        {
            return Ok(());
        }
        if activity == ObservedRunActivity::Idle {
            // A delayed idle must never settle a new prompt dispatched after the previous result.
            for id in n
                .params
                .get("orphanedMessageUuids")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                complete(
                    owner,
                    run,
                    &serde_json::json!({"is_error":true,"user_message_uuid":id}),
                    None,
                )
                .await?;
            }
            finish_own_turn(own_turn, run, events).await?;
        }
        return events
            .send(SessionLifecycleFact::ObservedActivity {
                run: generation,
                activity,
            })
            .await;
    }
    if matches!(n.method, Notice::Init | Notice::Commands)
        && let Some(view) = skills(&n.params)
    {
        events
            .send(SessionLifecycleFact::SkillView {
                run: generation,
                view,
            })
            .await?;
    }
    let update = {
        let mut state = locked(&owner.state);
        let r = state.routes.get_mut(&run).ok_or(EventRefusal::Retired)?;
        if observed_work(&n)
            && let Some(key) = matching_prompt(r, &n.params)
            && let Some(work) = r.pending.get_mut(&key)
        {
            work.observed_work = true;
        }
        r.settings.reconcile(&n).then(|| r.settings.catalogue())
    };
    let mut observations = session.projection.observe(&n);
    // As on the ACP stream, only actual work starts an unsolicited turn.
    // A foreground handover already ends it in the session owner.
    if locked(&owner.state).ledger.current_turn(run).is_some() {
        *own_turn = None;
    } else if own_turn.is_none()
        && matches!(n.method, Notice::Assistant | Notice::Partial)
        && n.params
            .get("parent_tool_use_id")
            .is_none_or(Value::is_null)
        && !observations.is_empty()
    {
        let turn = TurnId(Uuid::now_v7());
        events
            .send(SessionLifecycleFact::OwnTurnObserved {
                run: generation,
                turn,
            })
            .await?;
        *own_turn = Some(turn);
    }
    if let Some(catalog) = update {
        let settings = catalog.to_session_settings();
        let record = catalog.into_record();
        if let Some(mode) = &record.current_mode {
            events
                .send(SessionLifecycleFact::CatalogueObserved {
                    run: generation,
                    update: ProviderSettingsUpdate::CurrentMode(mode.clone()),
                })
                .await?;
        }
        events
            .send(SessionLifecycleFact::CatalogueObserved {
                run: generation,
                update: ProviderSettingsUpdate::ConfigOptions {
                    options: record.config_options.clone(),
                    model_reasoning: Some(record.model_reasoning.clone()),
                },
            })
            .await?;
        observations.push(SessionObservation::Event(SessionEvent::SettingsChanged {
            settings,
        }));
    }
    if !observations.is_empty() {
        events
            .send(SessionLifecycleFact::StreamFlush {
                run: generation,
                turn: StreamTurn::AtIngress,
                observations,
            })
            .await?;
    }
    if n.method == Notice::Result {
        if n.params.get("origin").is_some_and(Value::is_object) {
            finish_own_turn(own_turn, run, events).await?;
        }
        complete(owner, run, &n.params, Some(events)).await?;
    }
    Ok(())
}
async fn finish_own_turn(
    own_turn: &mut Option<TurnId>,
    run: TransportRun,
    events: &SessionLifecyclePort,
) -> Result<(), EventRefusal> {
    if let Some(turn) = own_turn.take() {
        events
            .send(SessionLifecycleFact::ObservedTurnEnded {
                run: run.generation,
                turn,
                outcome: TurnOutcome::Ended {
                    stop_reason: StopReason::EndTurn,
                    local_cause: None,
                },
            })
            .await?;
    }
    Ok(())
}
pub(super) fn settle_reply(
    owner: &Owner,
    run: TransportRun,
    reply: switchboard_harness_shared_mechanics::StampedMessage<DispatchAuthorization, Reply>,
) {
    if let Some(route) = locked(&owner.state).routes.get_mut(&run) {
        reply.process(|key, result| dispatch::settle(route, key, result));
    }
}
pub(super) async fn observe(
    owner: &Owner,
    run: TransportRun,
    session: &mut HeldSession,
    events: &SessionLifecyclePort,
    mut replies: CarrierReceiver<DispatchAuthorization, Reply>,
) {
    if let Some(view) = session.skills.take()
        && events
            .send(SessionLifecycleFact::SkillView {
                run: run.generation,
                view,
            })
            .await
            .is_err()
    {
        return;
    }
    let mut own_turn = None;
    for new_provider_session_id in session.opening_resets.drain(..) {
        if events
            .send(SessionLifecycleFact::ConversationReset {
                run: run.generation,
                new_provider_session_id,
            })
            .await
            .is_err()
        {
            return;
        }
    }
    let failure = loop {
        let note = tokio::select! {
            biased;
            event = session.client.next_event() => event,
            reply = replies.recv() => {
                let Some(reply) = reply else { return };
                settle_reply(owner, run, reply);
                continue;
            }
        };
        let Some(n) = note else {
            break BridgeError::OutcomeUnknown("notification stream closed".into());
        };
        if n.method == Notice::Unauthorized {
            break BridgeError::Unauthorized("full access observed without approval".into());
        }
        if n.method == Notice::Ended {
            let detail = n
                .params
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Claude session ended");
            break BridgeError::OutcomeUnknown(sanitized_detail(detail, 512));
        }
        if n.params.get("sessionId").and_then(Value::as_str)
            != Some(session.settings.session_id.as_str())
        {
            warn_bridge(
                "invalid_session",
                "Notification did not match the live session",
            );
            continue;
        }
        if matches!(n.method, Notice::Question | Notice::Approval) {
            if !admit(owner, run, &n) {
                break BridgeError::OutcomeUnknown(
                    "could not deliver approval request or denial".into(),
                );
            }
            continue;
        }
        if n.method == Notice::Withdrawn {
            let Some(id) = n.params.get("requestId").and_then(Value::as_str) else {
                warn_bridge("invalid_withdrawal", "Missing approval request ID");
                continue;
            };
            if let Some(attachment) = (owner.config.approvals)() {
                attachment.end(run, Some(id), MacWaitCause::AgentAskWithdrawn);
            }
            continue;
        }
        if publish(owner, run, n, session, events, &mut own_turn)
            .await
            .is_err()
        {
            break BridgeError::OutcomeUnknown("session event delivery ended".into());
        }
    };
    let code = if matches!(failure, BridgeError::Unauthorized(_)) {
        "unauthorized_full_access"
    } else {
        "session_ended"
    };
    warn_bridge(code, &failure.to_string());
    {
        let mut state = locked(&owner.state);
        state.ledger.retire_run(run);
        if let Some(route) = state.routes.get_mut(&run) {
            route.settle_pending(failure);
        }
    }
    let _ = events
        .send(SessionLifecycleFact::RunObservationFailed {
            run: run.generation,
        })
        .await;
}

#[cfg(test)]
#[path = "reader_test.rs"]
mod tests;
