//! Turn Cursor's blocking ask_question extension into a canonical Question.

use crate::approval_turn_cancellation::{
    AcpApprovalConnection, AcpPeerCancellation, AcpResponseTracking,
};
use std::{collections::BTreeMap, sync::Arc};

use agent_client_protocol::{Agent, ConnectionTo, Dispatch, Error, HandleDispatchFrom, Handled};
use serde::Deserialize;
use serde_json::{Value, json};
use session_event_model::{
    ChoiceOption, QuestionAnswerValue, QuestionField, QuestionFields, QuestionRequest,
    QuestionResponse,
};

use super::{
    OwnerApprovalBindings,
    managed_refusal_reason::{CustodyFallthrough, refine_managed_refusal},
};
use crate::{AcpRequestPayloads, AcpRequestPolicy, owner_callback_routing::OwnerCallbackRouting};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CursorAskQuestion {
    tool_call_id: String,
    title: Option<String>,
    questions: Vec<CursorQuestion>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CursorQuestion {
    id: String,
    prompt: String,
    options: Vec<CursorChoice>,
    #[serde(default)]
    allow_multiple: bool,
}

#[derive(Deserialize)]
struct CursorChoice {
    id: String,
    label: String,
}

pub(super) struct ProviderCursorQuestionHandler<P: AcpRequestPayloads> {
    tool_registry: Arc<OwnerCallbackRouting>,
    approval_bindings: OwnerApprovalBindings<P>,
    request_policy: Arc<AcpRequestPolicy<P>>,
    callback_claims: Arc<crate::provider_callback_claims::ProviderCallbackClaims>,
    no_answer_carriers: crate::approval_bridge::NoAnswerCarriers,
}

impl<P: AcpRequestPayloads> ProviderCursorQuestionHandler<P> {
    pub(super) fn new(
        tool_registry: Arc<OwnerCallbackRouting>,
        approval_bindings: OwnerApprovalBindings<P>,
        request_policy: Arc<AcpRequestPolicy<P>>,
        callback_claims: Arc<crate::provider_callback_claims::ProviderCallbackClaims>,
        no_answer_carriers: crate::approval_bridge::NoAnswerCarriers,
    ) -> Self {
        Self {
            tool_registry,
            approval_bindings,
            request_policy,
            callback_claims,
            no_answer_carriers,
        }
    }

    fn request_from_cursor(
        session_id: &str,
        response_id: &impl serde::Serialize,
        cursor: CursorAskQuestion,
    ) -> Result<QuestionRequest, Error> {
        let fields = cursor
            .questions
            .into_iter()
            .map(|question| {
                let options = question
                    .options
                    .into_iter()
                    .map(|option| ChoiceOption {
                        option_id: option.id,
                        label: option.label,
                    })
                    .collect();
                if question.allow_multiple {
                    QuestionField::MultiChoice {
                        field_id: question.id,
                        label: question.prompt,
                        description: None,
                        required: true,
                        options,
                        min: None,
                        max: None,
                    }
                } else {
                    QuestionField::SingleChoice {
                        field_id: question.id,
                        label: question.prompt,
                        description: None,
                        required: true,
                        options,
                    }
                }
            })
            .collect();
        let fields = QuestionFields::new(fields).map_err(|_| Error::invalid_params())?;
        let request_id = serde_json::to_string(&(session_id, response_id))
            .map_err(|_| Error::internal_error())?;
        let _tool_call_id = cursor.tool_call_id;
        Ok(QuestionRequest {
            request_id,
            prompt: cursor
                .title
                .unwrap_or_else(|| "Answer questions".to_owned()),
            fields,
        })
    }
}

fn cursor_answer(response: QuestionResponse, field_order: &[String]) -> Value {
    match response {
        QuestionResponse::Answered { content } if content.is_empty() => {
            json!({"outcome":{"outcome":"skipped"}})
        }
        QuestionResponse::Answered { content } => {
            let answers = answers_in_field_order(content, field_order);
            json!({"outcome":{"outcome":"answered","answers":answers}})
        }
        QuestionResponse::Declined => json!({"outcome":{"outcome":"skipped"}}),
        QuestionResponse::Cancelled => json!({"outcome":{"outcome":"cancelled"}}),
    }
}

fn answers_in_field_order(
    mut content: BTreeMap<String, QuestionAnswerValue>,
    field_order: &[String],
) -> Vec<Value> {
    field_order
        .iter()
        .filter_map(|field_id| {
            let QuestionAnswerValue::SelectedOptions {
                selected_option_ids,
            } = content.remove(field_id)?
            else {
                return None;
            };
            Some(json!({"questionId":field_id,"selectedOptionIds":selected_option_ids}))
        })
        .collect()
}

impl<P: AcpRequestPayloads> HandleDispatchFrom<Agent> for ProviderCursorQuestionHandler<P> {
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
        if request.method() != "cursor/ask_question" {
            return Ok(Handled::No {
                message: Dispatch::Request(request, responder),
                retry: false,
            });
        }
        if responder.cancellation().is_cancelled() {
            self.callback_claims
                .retire_or_suppress_withdrawn(responder.id());
            drop(responder);
            return Ok(Handled::Yes);
        }
        let cursor = match serde_json::from_value::<CursorAskQuestion>(request.params().clone()) {
            Ok(cursor) => cursor,
            Err(_) => {
                responder.respond_with_error(Error::invalid_params())?;
                return Ok(Handled::Yes);
            }
        };
        let Some(crate::owner_callback_routing::ToolCallOwner {
            session_id,
            run,
            turn,
        }) = self.tool_registry.resolve_session(&cursor.tool_call_id)
        else {
            if responder.cancellation().is_cancelled() {
                self.callback_claims
                    .retire_or_suppress_withdrawn(responder.id());
                drop(responder);
                return Ok(Handled::Yes);
            }
            tracing::warn!("unresolved Cursor question request");
            responder.respond(json!({"outcome":{"outcome":"cancelled"}}))?;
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
            tracing::warn!("Cursor question has no active Turn context");
            responder.respond(json!({"outcome":{"outcome":"cancelled"}}))?;
            return Ok(Handled::Yes);
        };
        let Some(response_guard) = context.track_response(
            "cursor/ask_question",
            responder.id(),
            responder.cancellation(),
        ) else {
            if responder.cancellation().is_cancelled() {
                self.callback_claims
                    .retire_or_suppress_withdrawn(responder.id());
                drop(responder);
                return Ok(Handled::Yes);
            }
            responder.respond(json!({"outcome":{"outcome":"cancelled"}}))?;
            return Ok(Handled::Yes);
        };
        let port = Arc::clone(&self.request_policy);
        let request_cancellation = responder.cancellation();
        let (custody_translated, mut fallthrough) =
            match (self.approval_bindings.approval_custody(), context.turn) {
                (None, _) => (None, Some(CustodyFallthrough::NoApprovalCustody)),
                (Some(_), None) => (None, Some(CustodyFallthrough::NoPromptTurn)),
                (Some(custody_scope), Some(admitted_turn)) => {
                    let wire = serde_json::from_value::<
                        crate::approval_bridge::CursorAskQuestionWire,
                    >(request.params().clone());
                    let title = cursor.title.as_deref().unwrap_or("Answer questions");
                    match wire {
                        Ok(wire) => {
                            match crate::approval_bridge::translate_cursor_question_request(&wire) {
                                Ok((offer, table)) => (
                                    Some((custody_scope, admitted_turn, wire, offer, table)),
                                    None,
                                ),
                                Err(uncarriable) => {
                                    let ask = crate::approval_bridge::OpenAsk::new(
                                        crate::approval_bridge::AskingRun {
                                            provider_session_id: session_id,
                                            incarnation: context.incarnation,
                                            generation: context.generation,
                                        },
                                        crate::UnansweredAskKind::Question,
                                        title,
                                        self.no_answer_carriers,
                                        custody_scope.unanswered_ask_sink(),
                                    );
                                    match uncarriable {
                                        switchboard_approval_ports::UncarriableAsk::TooLarge {
                                            bytes,
                                            maximum,
                                        } => ask.finish_too_large(
                                            bytes,
                                            maximum,
                                            responder,
                                            response_guard,
                                            &self.callback_claims,
                                            || json!({"outcome":{"outcome":"cancelled"}}),
                                        )?,
                                        other => ask.finish_unshowable(
                                            &other,
                                            responder,
                                            response_guard,
                                            &self.callback_claims,
                                            || json!({"outcome":{"outcome":"cancelled"}}),
                                        )?,
                                    }
                                    return Ok(Handled::Yes);
                                }
                            }
                        }
                        Err(_) => {
                            let ask = crate::approval_bridge::OpenAsk::new(
                                crate::approval_bridge::AskingRun {
                                    provider_session_id: session_id,
                                    incarnation: context.incarnation,
                                    generation: context.generation,
                                },
                                crate::UnansweredAskKind::Question,
                                title,
                                self.no_answer_carriers,
                                custody_scope.unanswered_ask_sink(),
                            );
                            ask.finish_unshowable(
                                &switchboard_approval_ports::UncarriableAsk::InvalidOffer(
                                    switchboard_approval_ports::UncarriableShape::UnsupportedShape,
                                ),
                                responder,
                                response_guard,
                                &self.callback_claims,
                                || json!({"outcome":{"outcome":"cancelled"}}),
                            )?;
                            return Ok(Handled::Yes);
                        }
                    }
                }
            };
        let (responder, response_guard) =
            if let Some((custody_scope, admitted_turn, wire, offer, table)) = custody_translated {
                let sdk_id = responder.id().clone();
                let is_batch = self.callback_claims.is_batch_request(&sdk_id);
                match custody_scope.admit_translated_ask(
                    crate::approval_bridge::AdmittedAskScope {
                        provider_session_id: session_id.clone(),
                        incarnation: context.incarnation,
                        generation: context.generation,
                        turn: admitted_turn,
                        tool_call: switchboard_approval_ports::ApprovalToolCallId::from_agent(
                            &wire.tool_call_id,
                        ),
                        sdk_id,
                        callback_claims: Arc::clone(&self.callback_claims),
                        is_batch,
                    },
                    offer,
                    crate::approval_bridge::PendingAgentResponder::CursorQuestion {
                        responder,
                        table,
                    },
                    response_guard,
                    request_cancellation.clone(),
                    &connection,
                ) {
                    Ok(_wait_id) => return Ok(Handled::Yes),
                    Err(returned) => match *returned {
                        crate::approval_bridge::AdmitTranslatedAskError::TurnCancelled {
                            responder:
                                crate::approval_bridge::PendingAgentResponder::CursorQuestion {
                                    responder,
                                    ..
                                },
                            response_guard,
                        } => {
                            let result =
                                responder.respond(json!({"outcome":{"outcome":"cancelled"}}));
                            drop(response_guard);
                            result?;
                            return Ok(Handled::Yes);
                        }
                        crate::approval_bridge::AdmitTranslatedAskError::AlreadyWithdrawn => {
                            return Ok(Handled::Yes);
                        }
                        crate::approval_bridge::AdmitTranslatedAskError::Unbound {
                            responder:
                                crate::approval_bridge::PendingAgentResponder::CursorQuestion {
                                    responder,
                                    ..
                                },
                            response_guard,
                        } => {
                            fallthrough = Some(CustodyFallthrough::SessionUnbound);
                            (responder, response_guard)
                        }
                        _ => return Ok(Handled::Yes),
                    },
                }
            } else {
                (responder, response_guard)
            };
        if let Some(policy_refusal) = context.managed_refusal(port.as_ref()) {
            let refusal = refine_managed_refusal(policy_refusal, fallthrough);
            let claims = Arc::clone(&self.callback_claims);
            self.approval_bindings
                .spawn_callback(&connection, async move {
                    let declined = json!({"outcome":{"outcome":"cancelled"}});
                    let response = refusal.acp_question();
                    let (open, queued) = response_guard.commit(|disposition| match disposition {
                        crate::approval_response_barrier::ResponseCommitDisposition::Open => {
                            (true, responder.respond(response))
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
        let canonical = match Self::request_from_cursor(&session_id, responder.id(), cursor) {
            Ok(canonical) => canonical,
            Err(error) => {
                let declined = json!({"outcome":{"outcome":"cancelled"}});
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
        let field_order = canonical
            .fields
            .iter()
            .map(|field| match field {
                QuestionField::Text { field_id, .. }
                | QuestionField::Number { field_id, .. }
                | QuestionField::Boolean { field_id, .. }
                | QuestionField::SingleChoice { field_id, .. }
                | QuestionField::MultiChoice { field_id, .. } => field_id.clone(),
            })
            .collect::<Vec<_>>();
        let claims = Arc::clone(&self.callback_claims);
        self.approval_bindings
            .spawn_callback(&connection, async move {
                let response = context
                    .decide_question(
                        port.as_ref(),
                        canonical,
                        std::sync::Arc::new(AcpPeerCancellation(request_cancellation)),
                    )
                    .await;
                let response = cursor_answer(response, &field_order);
                let declined = cursor_answer(QuestionResponse::Cancelled, &field_order);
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
        "ProviderCursorQuestionHandler"
    }
}

#[cfg(test)]
#[path = "provider_cursor_question_test.rs"]
mod tests;
