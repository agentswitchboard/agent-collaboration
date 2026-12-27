//! Connection-task ownership and lifecycle for provider permission requests.

#[cfg(any(test, feature = "test-observation"))]
use super::ExternalProviderApprovalRefusalWarning;
use super::{ActiveApprovalContext, ExternalProviderApprovalRefusalReason};
use crate::{
    AcpRequestPayloads, AcpRequestPolicy, ApprovalPortOutcome, OwnerApprovalBindings,
    ProviderPersistenceTarget, approval_bridge::NoAnswerReason, map_permission_options,
    reviewed_approval_fields,
};
use agent_client_protocol::schema::v1::{
    RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
    SelectedPermissionOutcome,
};
use agent_client_protocol::{Agent, ConnectionTo, Error, Responder};
use session_event_model::ApprovalRequest;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::RwLock;

#[cfg(any(test, feature = "test-support"))]
pub(crate) type MalformedApprovalCallback<Context> = Arc<
    dyn Fn(Context, crate::RefusedApprovalOffer) -> crate::InteractionFuture<'static, ()>
        + Send
        + Sync,
>;

#[cfg(any(test, feature = "test-support"))]
pub(crate) type MalformedApprovalObserver<P> = Arc<
    Mutex<
        Option<
            MalformedApprovalCallback<
                <P as switchboard_harness_contracts::RequestPolicyPayloads>::Context,
            >,
        >,
    >,
>;

pub(super) struct PermissionDispatchState<P: AcpRequestPayloads> {
    pub(super) no_answer_carriers: crate::approval_bridge::NoAnswerCarriers,
    pub(super) request_policy: Arc<AcpRequestPolicy<P>>,
    pub(super) approval_bindings: OwnerApprovalBindings<P>,
    pub(super) callback_claims: Arc<crate::provider_callback_claims::ProviderCallbackClaims>,
    #[cfg(feature = "test-observation")]
    pub(super) frame_observation: Arc<crate::provider_frame_observation::ProviderFrameObservation>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) malformed_approval_observer: MalformedApprovalObserver<P>,
    pub(super) refusal_reasons:
        Arc<Mutex<HashMap<P::OperationId, ExternalProviderApprovalRefusalReason>>>,
    pub(super) endpoint_id: Arc<RwLock<Option<String>>>,
    pub(super) persistence_target: ProviderPersistenceTarget,
    #[cfg(any(test, feature = "test-observation"))]
    pub(super) refusal_warnings: Arc<Mutex<Vec<ExternalProviderApprovalRefusalWarning>>>,
    #[cfg(any(test, feature = "test-observation"))]
    pub(super) permission_outcome: Arc<std::sync::atomic::AtomicU8>,
}

pub(super) async fn record_permission_refusal<P: AcpRequestPayloads>(
    state: &PermissionDispatchState<P>,
    provider_session_id: &str,
    operation_id: Option<P::OperationId>,
    reason: ExternalProviderApprovalRefusalReason,
) {
    report_permission_refusal(state, provider_session_id, &reason).await;
    if let Some(operation_id) = operation_id
        && let Ok(mut reasons) = state.refusal_reasons.lock()
    {
        reasons.insert(operation_id, reason);
    }
}

async fn report_permission_refusal<P: AcpRequestPayloads>(
    state: &PermissionDispatchState<P>,
    provider_session_id: &str,
    reason: &ExternalProviderApprovalRefusalReason,
) {
    let endpoint = state
        .endpoint_id
        .read()
        .await
        .clone()
        .unwrap_or_else(|| "unknown".to_owned());
    tracing::warn!(
        endpoint = %endpoint,
        provider_session_id,
        method = "session/request_permission",
        reason_code = reason.code(),
        "provider permission request refused",
    );
    #[cfg(any(test, feature = "test-observation"))]
    if let Ok(mut warnings) = state.refusal_warnings.lock() {
        warnings.push(ExternalProviderApprovalRefusalWarning {
            endpoint,
            provider_session_id: provider_session_id.to_owned(),
            method: "session/request_permission",
            reason_code: reason.clone(),
        });
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReplyWriteOutcome {
    Enqueued,
    SilentlyRetired,
}

pub(super) async fn handle_incoming_permission_request<P: AcpRequestPayloads>(
    request: RequestPermissionRequest,
    responder: Responder<RequestPermissionResponse>,
    connection: ConnectionTo<Agent>,
    permission_callbacks: &crate::owner_callback_routing::OwnerCallbackRouting,
    permission_behavior: &dyn crate::ProviderBehavior,
    injected_mcp_names: &[crate::mcp_http_server::RouterMcpTool],
    dispatch_state: PermissionDispatchState<P>,
) -> Result<(), Error> {
    crate::provider_transport_diagnostics::record_callback_entered(
        crate::provider_transport_diagnostics::ProviderFrameKind::Permission,
    );
    if responder.cancellation().is_cancelled() {
        dispatch_state
            .callback_claims
            .retire_or_suppress_withdrawn(responder.id());
        drop(responder);
        return Ok(());
    }
    if !permission_callbacks.allows_session_permission(
        request.session_id.0.as_ref(),
        request.tool_call.tool_call_id.0.as_ref(),
    ) {
        let result = responder.respond(RequestPermissionResponse::new(
            RequestPermissionOutcome::Cancelled,
        ));
        #[cfg(any(test, feature = "test-observation"))]
        if result.is_ok() {
            dispatch_state
                .permission_outcome
                .store(1, std::sync::atomic::Ordering::Relaxed);
        }
        return result;
    }
    let scope = permission_callbacks.current_scope(request.session_id.0.as_ref());
    let context = dispatch_state
        .approval_bindings
        .active
        .lock()
        .ok()
        .and_then(|contexts| {
            contexts
                .get(request.session_id.0.as_ref())
                .filter(|context| {
                    scope.is_some_and(|(run, turn)| {
                        context.incarnation == run.incarnation
                            && context.generation == run.generation
                            && context.turn == Some(turn)
                    })
                })
                .cloned()
        });
    if let Some(context) = context.as_ref()
        && let Some(option) = super::permission_answer_without_person::option_without_a_person(
            &request,
            permission_behavior,
            injected_mcp_names,
        )
    {
        return super::permission_answer_without_person::answer_without_a_person(
            context,
            responder,
            option,
            &dispatch_state.callback_claims,
        );
    }
    if context.is_none() {
        record_permission_refusal(
            &dispatch_state,
            request.session_id.0.as_ref(),
            None,
            ExternalProviderApprovalRefusalReason::MissingPromptContext,
        )
        .await;
    }
    spawn_external_approval_dispatch(request, responder, connection, context, dispatch_state)
}

pub(super) fn spawn_external_approval_dispatch<P: AcpRequestPayloads>(
    request: RequestPermissionRequest,
    responder: Responder<RequestPermissionResponse>,
    connection: ConnectionTo<Agent>,
    context: Option<ActiveApprovalContext<P>>,
    state: PermissionDispatchState<P>,
) -> Result<(), Error> {
    let request_id = serde_json::to_string(&(request.session_id.0.as_ref(), responder.id()))
        .map_err(|_| Error::internal_error())?;
    if responder.cancellation().is_cancelled() {
        state
            .callback_claims
            .retire_or_suppress_withdrawn(responder.id());
        drop(responder);
        return Ok(());
    }
    let Some((context, response_guard)) = context.and_then(|context| {
        let guard = context.track_response(
            "session/request_permission",
            responder.id(),
            responder.cancellation(),
        )?;
        Some((context, guard))
    }) else {
        if responder.cancellation().is_cancelled() {
            state
                .callback_claims
                .retire_or_suppress_withdrawn(responder.id());
            drop(responder);
            return Ok(());
        }
        #[cfg(any(test, feature = "test-observation"))]
        state
            .permission_outcome
            .store(1, std::sync::atomic::Ordering::Relaxed);
        return responder.respond(RequestPermissionResponse::new(
            RequestPermissionOutcome::Cancelled,
        ));
    };
    let request_cancellation = responder.cancellation();
    let custody_route = match (state.approval_bindings.approval_custody(), context.turn) {
        (None, _) => Err(CustodyFallthrough::NoApprovalCustody),
        (Some(_), None) => Err(CustodyFallthrough::NoPromptTurn),
        (Some(custody_scope), Some(turn)) => {
            match crate::approval_bridge::translate_permission_request(&request) {
                Ok(translated) => Ok((custody_scope, turn, translated)),
                Err(switchboard_approval_ports::UncarriableAsk::TooLarge { bytes }) => {
                    #[cfg(any(test, feature = "test-observation"))]
                    state
                        .permission_outcome
                        .store(1, std::sync::atomic::Ordering::Relaxed);
                    return crate::approval_bridge::OpenAsk::for_permission(
                        &request,
                        context.incarnation,
                        context.generation,
                        state.no_answer_carriers,
                        custody_scope.unanswered_ask_sink(),
                    )
                    .finish_too_large_permission(
                        bytes,
                        responder,
                        response_guard,
                        &state.callback_claims,
                    );
                }
                Err(uncarriable) => Err(CustodyFallthrough::UncarriableAsk(uncarriable)),
            }
        }
    };
    if let Err(fallthrough) = &custody_route {
        warn_custody_fallthrough(request.session_id.0.as_ref(), fallthrough);
    }
    let (responder, response_guard) = if let Ok((custody_scope, turn, (offer, table))) =
        custody_route
    {
        let sdk_id = responder.id().clone();
        let is_batch = state.callback_claims.is_batch_request(&sdk_id);
        match custody_scope.admit_translated_ask(
            crate::approval_bridge::AdmittedAskScope {
                provider_session_id: request.session_id.0.to_string(),
                incarnation: context.incarnation,
                generation: context.generation,
                turn,
                tool_call: switchboard_approval_ports::ApprovalToolCallId::from_agent(
                    request.tool_call.tool_call_id.0.as_ref(),
                ),
                sdk_id,
                callback_claims: Arc::clone(&state.callback_claims),
                is_batch,
            },
            offer,
            crate::approval_bridge::PendingAgentResponder::Permission { responder, table },
            response_guard,
            request_cancellation.clone(),
            &connection,
        ) {
            Ok(_wait_id) => return Ok(()),
            Err(returned) => match *returned {
                crate::approval_bridge::AdmitTranslatedAskError::TurnCancelled {
                    responder:
                        crate::approval_bridge::PendingAgentResponder::Permission { responder, .. },
                    response_guard,
                } => {
                    let result = responder.respond(RequestPermissionResponse::new(
                        RequestPermissionOutcome::Cancelled,
                    ));
                    drop(response_guard);
                    return result;
                }
                crate::approval_bridge::AdmitTranslatedAskError::AlreadyWithdrawn => return Ok(()),
                crate::approval_bridge::AdmitTranslatedAskError::Unbound {
                    responder:
                        crate::approval_bridge::PendingAgentResponder::Permission { responder, .. },
                    response_guard,
                } => {
                    warn_custody_fallthrough(
                        request.session_id.0.as_ref(),
                        &CustodyFallthrough::SessionUnbound,
                    );
                    (responder, response_guard)
                }
                _ => return Ok(()),
            },
        }
    } else {
        (responder, response_guard)
    };
    let bindings = state.approval_bindings.clone();
    bindings.spawn_callback(&connection, async move {
        if let Some(refusal) = context.managed_refusal(state.request_policy.as_ref()) {
            #[cfg(feature = "test-observation")]
            let responder_id = responder.id().clone();
            let provider_session_id = request.session_id.0.to_string();
            let response: RequestPermissionResponse =
                serde_json::from_value(refusal.acp_permission())
                    .map_err(|_| Error::internal_error())?;
            let reason = ExternalProviderApprovalRefusalReason::Managed {
                refusal,
            };
            let operation_id = context.operation_id.as_ref().clone();
            #[cfg(any(test, feature = "test-observation"))]
            state
                .permission_outcome
                .store(1, std::sync::atomic::Ordering::Relaxed);
            #[cfg(feature = "test-observation")]
            let queue_witness = state
                .frame_observation
                .before_permission_reply(responder.id(), request_cancellation.clone())
                .await;
            let declined = RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled);
            let (committed, write_outcome, queued) = {
                // Lock order is refusal reasons, then the response scope.
                // The peer can finish the prompt as soon as its reply is
                // queued. Keep the reader fenced through the record write,
                // with hashing outside the scope lock.
                let mut reasons = state.refusal_reasons.lock().ok();
                let (open, write_outcome, queued) =
                    response_guard.commit(|disposition| match disposition {
                        crate::approval_response_barrier::ResponseCommitDisposition::Open => (
                            true,
                            ReplyWriteOutcome::Enqueued,
                            responder.respond(response),
                        ),
                        crate::approval_response_barrier::ResponseCommitDisposition::ScopeClosed => {
                            (
                                false,
                                ReplyWriteOutcome::Enqueued,
                                responder.respond(declined),
                            )
                        }
                        crate::approval_response_barrier::ResponseCommitDisposition::PeerWithdrawn => {
                            state
                                .callback_claims
                                .retire_or_suppress_withdrawn(responder.id());
                            drop(responder);
                            (false, ReplyWriteOutcome::SilentlyRetired, Ok(()))
                        }
                    });
                let committed = open && queued.is_ok();
                if committed && let Some(reasons) = reasons.as_mut() {
                    reasons.insert(operation_id, reason.clone());
                }
                (committed, write_outcome, queued)
            };
            drop(response_guard);
            #[cfg(feature = "test-observation")]
            if write_outcome == ReplyWriteOutcome::Enqueued
                && queued.is_ok()
                && let Some(witness) = queue_witness
            {
                let _fixture = witness.send(());
            }
            #[cfg(not(feature = "test-observation"))]
            let _write_outcome = write_outcome;
            if committed {
                report_permission_refusal(&state, &provider_session_id, &reason).await;
                #[cfg(feature = "test-observation")]
                state
                    .frame_observation
                    .record_managed_permission_enqueue(responder_id);
                if !request_cancellation.is_cancelled() {
                    context
                        .cancel_after_refusal(Arc::clone(&state.request_policy), refusal)
                        .await;
                }
            }
            return queued;
        }
        let ask = crate::approval_bridge::OpenAsk::new(
            crate::approval_bridge::AskingRun {
                provider_session_id: request.session_id.0.to_string(),
                incarnation: context.incarnation,
                generation: context.generation,
            },
            crate::UnansweredAskKind::Permission,
            &reviewed_approval_fields(&request.tool_call).title,
            state.no_answer_carriers,
            state
                .approval_bindings
                .approval_custody()
                .and_then(|custody| custody.unanswered_ask_sink()),
        );
        let outcome = handle_contextual_permission_request(
            context,
            request,
            request_id,
            request_cancellation.clone(),
            &state,
        )
        .await;
        #[cfg(feature = "test-observation")]
        let queue_witness = state
            .frame_observation
            .before_permission_reply(responder.id(), request_cancellation)
            .await;
        let selected = matches!(outcome, Ok(RequestPermissionOutcome::Selected(_)));
        let no_answer = outcome.as_ref().err().copied();
        let response = match outcome {
            Ok(outcome) => Ok(RequestPermissionResponse::new(outcome)),
            Err(reason) => ask.error_for(reason).map_or_else(
                || {
                    Ok(RequestPermissionResponse::new(
                        RequestPermissionOutcome::Cancelled,
                    ))
                },
                Err,
            ),
        };
        let declined = RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled);
        let (open, write_outcome, queued) =
            response_guard.commit(|disposition| match disposition {
                crate::approval_response_barrier::ResponseCommitDisposition::Open => (
                    true,
                    ReplyWriteOutcome::Enqueued,
                    responder.respond_with_result(response),
                ),
                crate::approval_response_barrier::ResponseCommitDisposition::ScopeClosed => (
                    false,
                    ReplyWriteOutcome::Enqueued,
                    responder.respond(declined),
                ),
                crate::approval_response_barrier::ResponseCommitDisposition::PeerWithdrawn => {
                    state
                        .callback_claims
                        .retire_or_suppress_withdrawn(responder.id());
                    drop(responder);
                    (false, ReplyWriteOutcome::SilentlyRetired, Ok(()))
                }
            });
        drop(response_guard);
        if open
            && queued.is_ok()
            && let Some(reason) = no_answer
        {
            ask.answered_without(reason);
        }
        #[cfg(any(test, feature = "test-observation"))]
        state.permission_outcome.store(
            if open && selected { 2 } else { 1 },
            std::sync::atomic::Ordering::Relaxed,
        );
        #[cfg(not(any(test, feature = "test-observation")))]
        let _observation = (open, selected);
        #[cfg(feature = "test-observation")]
        if write_outcome == ReplyWriteOutcome::Enqueued
            && queued.is_ok()
            && let Some(witness) = queue_witness
        {
            let _fixture = witness.send(());
        }
        #[cfg(not(feature = "test-observation"))]
        let _write_outcome = write_outcome;
        queued
    })
}

/// Why a permission request did not enter approval custody and goes on to
/// the Host's request policy instead.
#[derive(Debug)]
enum CustodyFallthrough {
    /// This Host has no approval custody attached (an unenrolled Host).
    NoApprovalCustody,
    /// The request arrived with no prompt turn to tie it to.
    NoPromptTurn,
    /// The ask could not be carried to custody exactly.
    UncarriableAsk(switchboard_approval_ports::UncarriableAsk),
    /// Custody holds no binding for this provider session.
    SessionUnbound,
}

impl CustodyFallthrough {
    const fn code(&self) -> &'static str {
        match self {
            Self::NoApprovalCustody => "no_approval_custody",
            Self::NoPromptTurn => "no_prompt_turn",
            Self::UncarriableAsk(_) => "uncarriable_ask",
            Self::SessionUnbound => "session_unbound",
        }
    }
}

/// Says why a permission request skipped approval custody, so a refusal that
/// follows is never mistaken for a missing approval system.
fn warn_custody_fallthrough(provider_session_id: &str, fallthrough: &CustodyFallthrough) {
    let uncarriable = match fallthrough {
        CustodyFallthrough::UncarriableAsk(reason) => Some(reason.to_string()),
        CustodyFallthrough::NoApprovalCustody
        | CustodyFallthrough::NoPromptTurn
        | CustodyFallthrough::SessionUnbound => None,
    };
    tracing::warn!(
        provider_session_id,
        method = "session/request_permission",
        custody_fallthrough = fallthrough.code(),
        uncarriable_reason = uncarriable.as_deref(),
        "provider permission request did not enter approval custody",
    );
}

/// The outcome to answer with, or why nobody could be asked for one.
async fn handle_contextual_permission_request<P: AcpRequestPayloads>(
    context: ActiveApprovalContext<P>,
    request: RequestPermissionRequest,
    request_id: String,
    request_cancellation: agent_client_protocol::RequestCancellation,
    state: &PermissionDispatchState<P>,
) -> Result<RequestPermissionOutcome, NoAnswerReason> {
    let provider_session_id = request.session_id.0.to_string();
    let reviewed = reviewed_approval_fields(&request.tool_call);
    let options = match map_permission_options(request.options, state.persistence_target) {
        Ok(options) => options,
        Err(refused) => {
            tracing::warn!(
                reason_code = refused.reason,
                option_count = refused.options.len(),
                "malformed ACP permission offer refused"
            );
            #[cfg(any(test, feature = "test-support"))]
            {
                let observer = state
                    .malformed_approval_observer
                    .lock()
                    .ok()
                    .and_then(|observer| observer.clone());
                if let Some(observer) = observer {
                    observer(
                        context.approval.as_ref().clone(),
                        crate::RefusedApprovalOffer {
                            request_id,
                            reason: refused.reason,
                            title: reviewed.title,
                            description: reviewed.description,
                            subject: reviewed.subject,
                            options: refused.options,
                        },
                    )
                    .await;
                }
            }
            return Err(NoAnswerReason::NotAsked);
        }
    };
    let canonical_request = ApprovalRequest {
        request_id,
        title: reviewed.title,
        description: reviewed.description,
        subject: reviewed.subject,
        options_origin: session_event_model::OptionsOrigin::AgentOffered,
        options,
    };
    let outcome = context
        .decide_approval(
            state.request_policy.as_ref(),
            canonical_request,
            request_cancellation,
        )
        .await;
    match outcome {
        ApprovalPortOutcome::Selected { option_id, .. } => Ok(RequestPermissionOutcome::Selected(
            SelectedPermissionOutcome::new(option_id),
        )),
        ApprovalPortOutcome::Cancelled => Ok(RequestPermissionOutcome::Cancelled),
        ApprovalPortOutcome::Unavailable => {
            record_permission_refusal(
                state,
                &provider_session_id,
                Some(context.operation_id.as_ref().clone()),
                ExternalProviderApprovalRefusalReason::ApprovalBrokerUnavailable,
            )
            .await;
            Err(NoAnswerReason::NotAsked)
        }
    }
}
