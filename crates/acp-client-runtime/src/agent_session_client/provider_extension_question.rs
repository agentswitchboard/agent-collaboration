//! Route a declared question extension through the active turn and its approval barrier.
use super::OwnerApprovalBindings;
use crate::{AcpRequestPayloads, AcpRequestPolicy, owner_callback_routing::OwnerCallbackRouting};
use agent_client_protocol::{Agent, ConnectionTo, Dispatch, Error, HandleDispatchFrom, Handled};
use session_event_model::QuestionResponse;
use std::sync::Arc;

pub(super) struct ProviderExtensionQuestionHandler<P: AcpRequestPayloads> {
    extension: Arc<dyn crate::ProviderBehavior>,
    tool_registry: Arc<OwnerCallbackRouting>,
    approval_bindings: OwnerApprovalBindings<P>,
    request_policy: Arc<AcpRequestPolicy<P>>,
    callback_claims: Arc<crate::provider_callback_claims::ProviderCallbackClaims>,
}

impl<P: AcpRequestPayloads> ProviderExtensionQuestionHandler<P> {
    pub(super) fn new(
        extension: Arc<dyn crate::ProviderBehavior>,
        tool_registry: Arc<OwnerCallbackRouting>,
        approval_bindings: OwnerApprovalBindings<P>,
        request_policy: Arc<AcpRequestPolicy<P>>,
        callback_claims: Arc<crate::provider_callback_claims::ProviderCallbackClaims>,
    ) -> Self {
        Self {
            extension,
            tool_registry,
            approval_bindings,
            request_policy,
            callback_claims,
        }
    }
}
impl<P: AcpRequestPayloads> HandleDispatchFrom<Agent> for ProviderExtensionQuestionHandler<P> {
    async fn handle_dispatch_from(
        &mut self,
        message: Dispatch,
        connection: ConnectionTo<Agent>,
    ) -> Result<Handled<Dispatch>, Error> {
        let Dispatch::Request(request, responder) = message else {
            return Ok(Handled::No {
                message,
                retry: false,
            });
        };
        let Some(extension) = self
            .extension
            .question_extension()
            .filter(|ext| ext.method() == request.method())
        else {
            return Ok(Handled::No {
                message: Dispatch::Request(request, responder),
                retry: false,
            });
        };
        if responder.cancellation().is_cancelled() {
            self.callback_claims
                .retire_or_suppress_withdrawn(responder.id());
            drop(responder);
            return Ok(Handled::Yes);
        }
        let Some(crate::ExtensionQuestion {
            tool_call_id,
            request: canonical,
            encoder,
        }) = extension.decode_request(request.params())
        else {
            responder.respond_with_error(Error::invalid_params())?;
            return Ok(Handled::Yes);
        };
        let Some(crate::owner_callback_routing::ToolCallOwner {
            session_id,
            run,
            turn,
        }) = self.tool_registry.resolve_session(&tool_call_id)
        else {
            if responder.cancellation().is_cancelled() {
                self.callback_claims
                    .retire_or_suppress_withdrawn(responder.id());
                drop(responder);
                return Ok(Handled::Yes);
            }
            tracing::warn!("unresolved extension question request");
            responder.respond(encoder.encode(QuestionResponse::Cancelled))?;
            return Ok(Handled::Yes);
        };
        let context = self
            .approval_bindings
            .active
            .lock()
            .ok()
            .and_then(|contexts| {
                contexts
                    .get(&session_id)
                    .filter(|context| {
                        context.incarnation == run.incarnation
                            && context.generation == run.generation
                            && context.turn == Some(turn)
                    })
                    .cloned()
            });
        if responder.cancellation().is_cancelled() {
            self.callback_claims
                .retire_or_suppress_withdrawn(responder.id());
            drop(responder);
            return Ok(Handled::Yes);
        }
        let Some(context) = context else {
            tracing::warn!("extension question has no active Turn context");
            responder.respond(encoder.encode(QuestionResponse::Cancelled))?;
            return Ok(Handled::Yes);
        };
        let Some(response_guard) =
            context.track_response(extension.method(), responder.id(), responder.cancellation())
        else {
            if responder.cancellation().is_cancelled() {
                self.callback_claims
                    .retire_or_suppress_withdrawn(responder.id());
                drop(responder);
                return Ok(Handled::Yes);
            }
            responder.respond(encoder.encode(QuestionResponse::Cancelled))?;
            return Ok(Handled::Yes);
        };
        let port = Arc::clone(&self.request_policy);
        let request_cancellation = responder.cancellation();
        let (responder, response_guard) = if let Some(custody_scope) =
            self.approval_bindings.approval_custody()
            && let Some(admitted_turn) = context.turn
            && let Some(content) = canonical.as_ref()
            && let Ok((offer, table)) = crate::approval_bridge::translate_question_request(content)
        {
            let sdk_id = responder.id().clone();
            let is_batch = self.callback_claims.is_batch_request(&sdk_id);
            match custody_scope.admit_translated_ask(
                crate::approval_bridge::AdmittedAskScope {
                    provider_session_id: session_id.clone(),
                    incarnation: context.incarnation,
                    generation: context.generation,
                    turn: admitted_turn,
                    tool_call: switchboard_approval_ports::ApprovalToolCallId::from_agent(
                        &tool_call_id,
                    ),
                    sdk_id,
                    callback_claims: Arc::clone(&self.callback_claims),
                    is_batch,
                },
                offer,
                crate::approval_bridge::PendingAgentResponder::ExtensionQuestion {
                    responder,
                    table,
                    encoder: Arc::clone(&encoder),
                },
                response_guard,
                request_cancellation.clone(),
                &connection,
            ) {
                Ok(_wait_id) => return Ok(Handled::Yes),
                Err(returned) => match *returned {
                    crate::approval_bridge::AdmitTranslatedAskError::TurnCancelled {
                        responder:
                            crate::approval_bridge::PendingAgentResponder::ExtensionQuestion {
                                responder,
                                ..
                            },
                        response_guard,
                    } => {
                        let result = responder.respond(encoder.encode(QuestionResponse::Cancelled));
                        drop(response_guard);
                        result?;
                        return Ok(Handled::Yes);
                    }
                    crate::approval_bridge::AdmitTranslatedAskError::AlreadyWithdrawn => {
                        return Ok(Handled::Yes);
                    }
                    crate::approval_bridge::AdmitTranslatedAskError::Unbound {
                        responder:
                            crate::approval_bridge::PendingAgentResponder::ExtensionQuestion {
                                responder,
                                ..
                            },
                        response_guard,
                    } => (responder, response_guard),
                    _ => return Ok(Handled::Yes),
                },
            }
        } else {
            (responder, response_guard)
        };
        if let Some(refusal) = context.managed_refusal(port.as_ref()) {
            let claims = Arc::clone(&self.callback_claims);
            self.approval_bindings
                .spawn_callback(&connection, async move {
                    let declined = encoder.encode(QuestionResponse::Cancelled);
                    let (open, queued) = response_guard.commit(|disposition| match disposition {
                        crate::approval_response_barrier::ResponseCommitDisposition::Open => {
                            (true, responder.respond(declined))
                        }
                        crate::approval_response_barrier::ResponseCommitDisposition::ScopeClosed => {
                            (false, responder.respond(declined))
                        }
                        crate::approval_response_barrier::ResponseCommitDisposition::PeerWithdrawn => {
                            claims.retire_or_suppress_withdrawn(responder.id());
                            drop(responder);
                            (false, Ok(()))
                        }
                    });
                    drop(response_guard);
                    if open && queued.is_ok() && !request_cancellation.is_cancelled() {
                        context.cancel_after_refusal(port, refusal).await;
                    }
                    queued
                })?;
            return Ok(Handled::Yes);
        }
        let canonical = match canonical {
            Some(content) => session_event_model::QuestionRequest {
                request_id: serde_json::to_string(&(&session_id, responder.id()))
                    .map_err(|_| Error::internal_error())?,
                prompt: content.prompt,
                fields: content.fields,
            },
            None => {
                let error = Error::invalid_params();
                let declined = encoder.encode(QuestionResponse::Cancelled);
                response_guard.commit(|disposition| match disposition {
                    crate::approval_response_barrier::ResponseCommitDisposition::Open => {
                        responder.respond_with_error(error)
                    }
                    crate::approval_response_barrier::ResponseCommitDisposition::ScopeClosed => {
                        responder.respond(declined)
                    }
                    crate::approval_response_barrier::ResponseCommitDisposition::PeerWithdrawn => {
                        self.callback_claims
                            .retire_or_suppress_withdrawn(responder.id());
                        drop(responder);
                        Ok(())
                    }
                })?;
                return Ok(Handled::Yes);
            }
        };

        let claims = Arc::clone(&self.callback_claims);
        self.approval_bindings
            .spawn_callback(&connection, async move {
                let response = context
                    .decide_question(port.as_ref(), canonical, request_cancellation)
                    .await;
                let response = encoder.encode(response);
                let declined = encoder.encode(QuestionResponse::Cancelled);
                response_guard.commit(|disposition| match disposition {
                    crate::approval_response_barrier::ResponseCommitDisposition::Open => {
                        responder.respond(response)
                    }
                    crate::approval_response_barrier::ResponseCommitDisposition::ScopeClosed => {
                        responder.respond(declined)
                    }
                    crate::approval_response_barrier::ResponseCommitDisposition::PeerWithdrawn => {
                        claims.retire_or_suppress_withdrawn(responder.id());
                        drop(responder);
                        Ok(())
                    }
                })
            })?;
        Ok(Handled::Yes)
    }

    fn describe_chain(&self) -> impl std::fmt::Debug {
        "ProviderExtensionQuestionHandler"
    }
}

// The SDK builder fixes the handler chain's type at compile time.
pub(super) struct OptionalQuestionHandler<P: AcpRequestPayloads>(
    pub(super) Option<ProviderExtensionQuestionHandler<P>>,
);
impl<P: AcpRequestPayloads> HandleDispatchFrom<Agent> for OptionalQuestionHandler<P> {
    async fn handle_dispatch_from(
        &mut self,
        message: Dispatch,
        connection: ConnectionTo<Agent>,
    ) -> Result<Handled<Dispatch>, Error> {
        match &mut self.0 {
            Some(handler) => handler.handle_dispatch_from(message, connection).await,
            None => Ok(Handled::No {
                message,
                retry: false,
            }),
        }
    }
    fn describe_chain(&self) -> impl std::fmt::Debug {
        self.0.as_ref().map(|_| "ProviderExtensionQuestionHandler")
    }
}
