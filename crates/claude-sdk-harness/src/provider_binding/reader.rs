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

fn prompt_result(authorization: DispatchAuthorization, data: &Value) -> DispatchResult {
    let Ok(result) = SdkResult::deserialize(data) else {
        warn_bridge("invalid_result", "Malformed Claude result fields");
        return DispatchResult::PromptFinished {
            authorization,
            outcome: WireOutcome::Unknown,
        };
    };
    let terminal = result.terminal_reason;
    let status = result.api_error_status;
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
                ProviderWireFailureKind::AuthenticationRequired,
                -32001,
                "sign in required",
            );
        }
        _ if status == Some(429) => {
            return rejected(
                ProviderWireFailureKind::QuotaExhausted,
                429,
                "rate limit exceeded",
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
            let error = result
                .errors
                .iter()
                .flatten()
                .copied()
                .chain(result.result.filter(|_| result.is_error == Some(true)))
                .find(|text| !text.trim().is_empty());
            if let Some(error) = error {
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
            stop_reason,
            local_cause: None,
            response: result.result.unwrap_or_default().to_owned(),
        }),
    }
}

fn complete(owner: &Owner, run: TransportRun, data: &Value) {
    let mut state = locked(&owner.state);
    let Some(route) = state.routes.get_mut(&run) else {
        return;
    };
    let Some(key) = route
        .pending
        .iter()
        .find(|(_, w)| {
            matches!(w.method, Method::Prompt)
                && (data.get("user_message_uuid") == w.params.get("messageUuid")
                    || data["user_message_uuids"].as_array().is_some_and(|ids| {
                        w.params
                            .get("messageUuid")
                            .is_some_and(|id| ids.contains(id))
                    })
                    || (data.get("origin").is_none_or(Value::is_null)
                        || data.pointer("/origin/kind").and_then(Value::as_str) == Some("human"))
                        && data.get("user_message_uuid").is_none()
                        && data.get("user_message_uuids").is_none())
        })
        .map(|(k, _)| k.clone())
    else {
        return;
    };
    let Some(work) = route.pending.remove(&key) else {
        return;
    };
    work.reply
        .send(WorkReply::Dispatch(prompt_result(key, data)));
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
                );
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
        complete(owner, run, &n.params);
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
