//! ACP form elicitation through the canonical Session Question port.

use crate::approval_turn_cancellation::{
    AcpApprovalConnection, AcpPeerCancellation, AcpResponseTracking,
};
use std::{collections::HashSet, sync::Arc};

use agent_client_protocol::schema::v1::{
    CreateElicitationRequest, ElicitationMode, ElicitationPropertySchema, ElicitationScope,
    MultiSelectItems,
};
use agent_client_protocol::{Agent, ConnectionTo, Dispatch, Error, HandleDispatchFrom, Handled};
use serde_json::{Value, json};
use session_event_model::{
    ChoiceOption, QuestionAnswerValue, QuestionField, QuestionFields, QuestionRequest,
    QuestionResponse,
};

use super::{
    OwnerApprovalBindings,
    managed_refusal_reason::{CustodyFallthrough, refine_managed_refusal},
};
use crate::{AcpRequestPayloads, AcpRequestPolicy};

pub(super) struct ProviderFormElicitationHandler<P: AcpRequestPayloads> {
    approval_bindings: OwnerApprovalBindings<P>,
    request_policy: Arc<AcpRequestPolicy<P>>,
    callback_claims: Arc<crate::provider_callback_claims::ProviderCallbackClaims>,
    no_answer_carriers: crate::approval_bridge::NoAnswerCarriers,
}

impl<P: AcpRequestPayloads> ProviderFormElicitationHandler<P> {
    pub(super) fn new(
        approval_bindings: OwnerApprovalBindings<P>,
        request_policy: Arc<AcpRequestPolicy<P>>,
        callback_claims: Arc<crate::provider_callback_claims::ProviderCallbackClaims>,
        no_answer_carriers: crate::approval_bridge::NoAnswerCarriers,
    ) -> Self {
        Self {
            approval_bindings,
            request_policy,
            callback_claims,
            no_answer_carriers,
        }
    }

    fn question_from_form(
        session_id: &str,
        response_id: &impl serde::Serialize,
        request: CreateElicitationRequest,
    ) -> Result<QuestionRequest, Error> {
        let ElicitationMode::Form(form) = request.mode else {
            return Err(Error::invalid_params());
        };
        let required = form
            .requested_schema
            .required
            .unwrap_or_default()
            .into_iter()
            .collect::<HashSet<_>>();
        let fields = form
            .requested_schema
            .properties
            .into_iter()
            .map(|(field_id, schema)| {
                let is_required = required.contains(&field_id);
                match schema {
                    ElicitationPropertySchema::String(schema) => {
                        let label = schema.title.unwrap_or_else(|| field_id.clone());
                        let description = schema.description;
                        let titled = schema.one_of.map(|options| {
                            options
                                .into_iter()
                                .map(|option| ChoiceOption {
                                    option_id: option.value,
                                    label: option.title,
                                })
                                .collect::<Vec<_>>()
                        });
                        let plain = schema.enum_values.map(|values| {
                            values
                                .into_iter()
                                .map(|value| ChoiceOption {
                                    option_id: value.clone(),
                                    label: value,
                                })
                                .collect::<Vec<_>>()
                        });
                        if let Some(options) = titled.or(plain) {
                            Ok(QuestionField::SingleChoice {
                                field_id,
                                label,
                                description,
                                required: is_required,
                                options,
                            })
                        } else {
                            Ok(QuestionField::Text {
                                field_id,
                                label,
                                description,
                                required: is_required,
                            })
                        }
                    }
                    ElicitationPropertySchema::Number(schema) => Ok(QuestionField::Number {
                        label: schema.title.unwrap_or_else(|| field_id.clone()),
                        description: schema.description,
                        field_id,
                        required: is_required,
                    }),
                    ElicitationPropertySchema::Integer(schema) => Ok(QuestionField::Number {
                        label: schema.title.unwrap_or_else(|| field_id.clone()),
                        description: schema.description,
                        field_id,
                        required: is_required,
                    }),
                    ElicitationPropertySchema::Boolean(schema) => Ok(QuestionField::Boolean {
                        label: schema.title.unwrap_or_else(|| field_id.clone()),
                        description: schema.description,
                        field_id,
                        required: is_required,
                    }),
                    ElicitationPropertySchema::Array(schema) => {
                        let options = match schema.items {
                            MultiSelectItems::String(items) => items
                                .values
                                .into_iter()
                                .map(|value| ChoiceOption {
                                    option_id: value.clone(),
                                    label: value,
                                })
                                .collect(),
                            MultiSelectItems::Titled(items) => items
                                .options
                                .into_iter()
                                .map(|option| ChoiceOption {
                                    option_id: option.value,
                                    label: option.title,
                                })
                                .collect(),
                            _ => return Err(Error::invalid_params()),
                        };
                        Ok(QuestionField::MultiChoice {
                            label: schema.title.unwrap_or_else(|| field_id.clone()),
                            description: schema.description,
                            field_id,
                            required: is_required,
                            options,
                            min: schema
                                .min_items
                                .and_then(|value| usize::try_from(value).ok()),
                            max: schema
                                .max_items
                                .and_then(|value| usize::try_from(value).ok()),
                        })
                    }
                    _ => Err(Error::invalid_params()),
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        let fields = QuestionFields::new(fields).map_err(|_| Error::invalid_params())?;
        let request_id = serde_json::to_string(&(session_id, response_id))
            .map_err(|_| Error::internal_error())?;
        Ok(QuestionRequest {
            request_id,
            prompt: request.message,
            fields,
        })
    }
}

fn elicitation_answer(response: QuestionResponse, fields: &QuestionFields) -> Value {
    match response {
        QuestionResponse::Answered { content } if content.is_empty() => {
            json!({"action":"accept","content":{}})
        }
        QuestionResponse::Answered { content } => {
            let mut values = serde_json::Map::new();
            for field in fields.iter() {
                let (field_id, value) = match field {
                    QuestionField::Text { field_id, .. } => (
                        field_id,
                        content.get(field_id).and_then(|value| match value {
                            QuestionAnswerValue::Text(text) => Some(json!(text)),
                            _ => None,
                        }),
                    ),
                    QuestionField::Number { field_id, .. } => (
                        field_id,
                        content.get(field_id).and_then(|value| match value {
                            QuestionAnswerValue::Number(number) => Some(json!(number)),
                            _ => None,
                        }),
                    ),
                    QuestionField::Boolean { field_id, .. } => (
                        field_id,
                        content.get(field_id).and_then(|value| match value {
                            QuestionAnswerValue::Boolean(boolean) => Some(json!(boolean)),
                            _ => None,
                        }),
                    ),
                    QuestionField::SingleChoice { field_id, .. } => (
                        field_id,
                        content.get(field_id).and_then(|value| match value {
                            QuestionAnswerValue::SelectedOptions {
                                selected_option_ids,
                            } if selected_option_ids.len() == 1 => selected_option_ids
                                .first()
                                .map(|option_id| json!(option_id)),
                            _ => None,
                        }),
                    ),
                    QuestionField::MultiChoice { field_id, .. } => (
                        field_id,
                        content.get(field_id).and_then(|value| match value {
                            QuestionAnswerValue::SelectedOptions {
                                selected_option_ids,
                            } => Some(json!(selected_option_ids)),
                            _ => None,
                        }),
                    ),
                };
                if let Some(value) = value {
                    values.insert(field_id.clone(), value);
                }
            }
            if values.len() != content.len() {
                json!({"action":"cancel"})
            } else {
                json!({"action":"accept","content":values})
            }
        }
        QuestionResponse::Declined => json!({"action":"decline"}),
        QuestionResponse::Cancelled => json!({"action":"cancel"}),
    }
}

impl<P: AcpRequestPayloads> HandleDispatchFrom<Agent> for ProviderFormElicitationHandler<P> {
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
        if request.method() != "elicitation/create" {
            return Ok(Handled::No {
                message: Dispatch::Request(request, responder),
                retry: false,
            });
        }
        crate::provider_transport_diagnostics::record_callback_entered(
            crate::provider_transport_diagnostics::ProviderFrameKind::Elicitation,
        );
        if responder.cancellation().is_cancelled() {
            self.callback_claims
                .retire_or_suppress_withdrawn(responder.id());
            drop(responder);
            return Ok(Handled::Yes);
        }
        let params = request.params();
        let request = match serde_json::from_value::<CreateElicitationRequest>(params.clone()) {
            Ok(request) => request,
            Err(parse_err) => {
                let is_url_mode = params.get("mode").and_then(Value::as_str) == Some("url");
                if !is_url_mode
                    && let Some(custody_scope) = self.approval_bindings.approval_custody()
                {
                    let detail =
                        crate::approval_bridge::diagnose_unreadable_form(params, &parse_err);
                    let uncarriable = switchboard_approval_ports::UncarriableAsk::InvalidOffer(
                        switchboard_approval_ports::UncarriableShape::UnreadableForm { detail },
                    );
                    let raw_session_id = params.get("sessionId").and_then(Value::as_str);
                    let raw_title = params
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("Agent form request");
                    let active_context = raw_session_id.and_then(|sid| {
                        self.approval_bindings
                            .active
                            .lock()
                            .ok()
                            .and_then(|contexts| contexts.get(sid).cloned())
                    });
                    if let (Some(sid), Some(context)) = (raw_session_id, active_context)
                        && let Some(response_guard) = context.track_response(
                            "elicitation/create",
                            responder.id(),
                            responder.cancellation(),
                        )
                    {
                        let ask = crate::approval_bridge::OpenAsk::new(
                            crate::approval_bridge::AskingRun {
                                provider_session_id: sid.to_owned(),
                                incarnation: context.incarnation,
                                generation: context.generation,
                            },
                            crate::UnansweredAskKind::Question,
                            raw_title,
                            self.no_answer_carriers,
                            custody_scope.unanswered_ask_sink(),
                        );
                        ask.finish_unshowable(
                            &uncarriable,
                            responder,
                            response_guard,
                            &self.callback_claims,
                            || json!({"action":"cancel"}),
                        )?;
                        return Ok(Handled::Yes);
                    }
                    if responder.cancellation().is_cancelled() {
                        self.callback_claims
                            .retire_or_suppress_withdrawn(responder.id());
                        drop(responder);
                        return Ok(Handled::Yes);
                    }
                    tracing::warn!(
                        kind = ?crate::UnansweredAskKind::Question,
                        provider_session_id = raw_session_id.unwrap_or("<none>"),
                        reason = %uncarriable,
                        "ask cannot be shown to a person; answered with reason without cancelling turn"
                    );
                    let reason = crate::approval_bridge::on_unshowable_ask(
                        crate::UnansweredAskKind::Question,
                        &uncarriable,
                    );
                    responder.respond_with_error(reason.acp_error())?;
                    return Ok(Handled::Yes);
                }
                responder.respond_with_error(Error::invalid_params())?;
                return Ok(Handled::Yes);
            }
        };
        if !matches!(request.mode, ElicitationMode::Form(_)) {
            responder.respond_with_error(Error::invalid_params())?;
            return Ok(Handled::Yes);
        }
        let ElicitationScope::Session(scope) = request.scope() else {
            if self.approval_bindings.approval_custody().is_some() {
                let uncarriable = switchboard_approval_ports::UncarriableAsk::InvalidOffer(
                    switchboard_approval_ports::UncarriableShape::NonSessionForm,
                );
                tracing::warn!(
                    kind = ?crate::UnansweredAskKind::Question,
                    provider_session_id = "<none>",
                    reason = %uncarriable,
                    "ask cannot be shown to a person; answered with reason without cancelling turn"
                );
                let reason = crate::approval_bridge::on_unshowable_ask(
                    crate::UnansweredAskKind::Question,
                    &uncarriable,
                );
                responder.respond_with_error(reason.acp_error())?;
            } else {
                responder.respond_with_error(Error::invalid_params())?;
            }
            return Ok(Handled::Yes);
        };
        let session_id = scope.session_id.0.to_string();
        let context = self
            .approval_bindings
            .active
            .lock()
            .ok()
            .and_then(|contexts| contexts.get(&session_id).cloned());
        if responder.cancellation().is_cancelled() {
            self.callback_claims
                .retire_or_suppress_withdrawn(responder.id());
            drop(responder);
            return Ok(Handled::Yes);
        }
        let Some(context) = context else {
            tracing::warn!("ACP elicitation has no active Turn context");
            responder.respond(json!({"action":"cancel"}))?;
            return Ok(Handled::Yes);
        };
        let Some(response_guard) = context.track_response(
            "elicitation/create",
            responder.id(),
            responder.cancellation(),
        ) else {
            if responder.cancellation().is_cancelled() {
                self.callback_claims
                    .retire_or_suppress_withdrawn(responder.id());
                drop(responder);
                return Ok(Handled::Yes);
            }
            responder.respond(json!({"action":"cancel"}))?;
            return Ok(Handled::Yes);
        };
        let port = Arc::clone(&self.request_policy);
        let request_cancellation = responder.cancellation();
        let (custody_translated, mut fallthrough) =
            match (self.approval_bindings.approval_custody(), context.turn) {
                (None, _) => (None, Some(CustodyFallthrough::NoApprovalCustody)),
                (Some(_), None) => (None, Some(CustodyFallthrough::NoPromptTurn)),
                (Some(custody_scope), Some(admitted_turn)) => {
                    match crate::approval_bridge::translate_form_request(&request) {
                        Ok((_sid, offer, table)) => {
                            (Some((custody_scope, admitted_turn, offer, table)), None)
                        }
                        Err(uncarriable) => {
                            let ask = crate::approval_bridge::OpenAsk::new(
                                crate::approval_bridge::AskingRun {
                                    provider_session_id: session_id,
                                    incarnation: context.incarnation,
                                    generation: context.generation,
                                },
                                crate::UnansweredAskKind::Question,
                                &request.message,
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
                                    || json!({"action":"cancel"}),
                                )?,
                                other => ask.finish_unshowable(
                                    &other,
                                    responder,
                                    response_guard,
                                    &self.callback_claims,
                                    || json!({"action":"cancel"}),
                                )?,
                            }
                            return Ok(Handled::Yes);
                        }
                    }
                }
            };
        let (responder, response_guard) =
            if let Some((custody_scope, admitted_turn, offer, table)) = custody_translated {
                let sdk_id = responder.id().clone();
                let is_batch = self.callback_claims.is_batch_request(&sdk_id);
                match custody_scope.admit_translated_ask(
                    crate::approval_bridge::AdmittedAskScope {
                        provider_session_id: session_id.clone(),
                        incarnation: context.incarnation,
                        generation: context.generation,
                        turn: admitted_turn,
                        // A session form names no tool call; its wait has no item.
                        tool_call: None,
                        sdk_id,
                        callback_claims: Arc::clone(&self.callback_claims),
                        is_batch,
                    },
                    offer,
                    crate::approval_bridge::PendingAgentResponder::Form { responder, table },
                    response_guard,
                    request_cancellation.clone(),
                    &connection,
                ) {
                    Ok(_wait_id) => return Ok(Handled::Yes),
                    Err(returned) => match *returned {
                        crate::approval_bridge::AdmitTranslatedAskError::TurnCancelled {
                            responder:
                                crate::approval_bridge::PendingAgentResponder::Form {
                                    responder, ..
                                },
                            response_guard,
                        } => {
                            let result = responder.respond(json!({"action":"cancel"}));
                            drop(response_guard);
                            result?;
                            return Ok(Handled::Yes);
                        }
                        crate::approval_bridge::AdmitTranslatedAskError::AlreadyWithdrawn => {
                            return Ok(Handled::Yes);
                        }
                        crate::approval_bridge::AdmitTranslatedAskError::Unbound {
                            responder:
                                crate::approval_bridge::PendingAgentResponder::Form {
                                    responder, ..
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
                    let declined = json!({"action":"cancel"});
                    let response = refusal.acp_form();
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
        let canonical = match Self::question_from_form(&session_id, responder.id(), request) {
            Ok(question) => question,
            Err(error) => {
                let declined = json!({"action":"cancel"});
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
        let fields = canonical.fields.clone();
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
                let response = elicitation_answer(response, &fields);
                let declined = elicitation_answer(QuestionResponse::Cancelled, &fields);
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
        "ProviderFormElicitationHandler"
    }
}
