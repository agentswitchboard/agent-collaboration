//! Tracking and immediate completion of open asks whose answers could not be
//! obtained or shown to a person.

use std::{collections::BTreeMap, sync::Arc};

use approval_request_protocol::TITLE_MAX_CHARACTERS;
use provider_session_machines::{SessionGeneration, session_owner::OwnerIncarnation};
use switchboard_approval_ports::UncarriableAsk;

use super::unanswered_ask_reason::{
    AskingRun, NoAnswerCarriers, NoAnswerReason, OpenAskCount, UnansweredAsk, UnansweredAskSink,
    on_too_large_ask, on_unshowable_ask,
};
use crate::{NoAnswerCarrier, UnansweredAskKind};

/// What one waiting ask tells its endpoint's sink.
pub(crate) struct OpenAsk {
    run: AskingRun,
    kind: UnansweredAskKind,
    title: String,
    carriers: NoAnswerCarriers,
    sink: Option<Arc<dyn UnansweredAskSink>>,
}

impl OpenAsk {
    pub(crate) fn new(
        run: AskingRun,
        kind: UnansweredAskKind,
        title: &str,
        carriers: NoAnswerCarriers,
        sink: Option<Arc<dyn UnansweredAskSink>>,
    ) -> Self {
        Self {
            run,
            kind,
            title: title.chars().take(TITLE_MAX_CHARACTERS).collect(),
            carriers,
            sink,
        }
    }

    /// The error to answer with instead of `cancelled`, for a program that
    /// passes its words on.
    pub(crate) fn error_for(
        &self,
        reason: &NoAnswerReason,
    ) -> Option<agent_client_protocol::Error> {
        match self.carriers.for_ask(self.kind, reason) {
            NoAnswerCarrier::ErrorCarriesReason => Some(reason.acp_error()),
            NoAnswerCarrier::CancelledThenMessage | NoAnswerCarrier::Cancelled => None,
        }
    }

    /// Asks for the correction its program needs. Call it once the answer has
    /// been handed to the connection.
    pub(crate) fn answered_without(&self, reason: NoAnswerReason) {
        let needs_message = match self.carriers.for_ask(self.kind, &reason) {
            NoAnswerCarrier::CancelledThenMessage => true,
            NoAnswerCarrier::ErrorCarriesReason | NoAnswerCarrier::Cancelled => false,
        };
        if needs_message && let Some(sink) = &self.sink {
            sink.ask_ended_without_answer(
                self.run.clone(),
                UnansweredAsk {
                    kind: self.kind,
                    title: self.title.clone(),
                    reason,
                },
            );
        }
    }

    fn finish_immediately<Response>(
        self,
        reason: NoAnswerReason,
        responder: agent_client_protocol::Responder<Response>,
        response_guard: crate::approval_response_barrier::PermissionResponseGuard,
        callback_claims: &crate::provider_callback_claims::ProviderCallbackClaims,
        cancelled: impl Fn() -> Response,
    ) -> Result<(), agent_client_protocol::Error>
    where
        Response: agent_client_protocol::JsonRpcResponse,
    {
        let response = self.error_for(&reason).map_or_else(|| Ok(cancelled()), Err);
        let (open, queued) = response_guard.commit(|disposition| match disposition {
            crate::approval_response_barrier::ResponseCommitDisposition::Open => {
                (true, responder.respond_with_result(response))
            }
            crate::approval_response_barrier::ResponseCommitDisposition::ScopeClosed => {
                (false, responder.respond(cancelled()))
            }
            crate::approval_response_barrier::ResponseCommitDisposition::PeerWithdrawn => {
                callback_claims.retire_or_suppress_withdrawn(responder.id());
                drop(responder);
                (false, Ok(()))
            }
        });
        drop(response_guard);
        if open && queued.is_ok() {
            self.answered_without(reason);
        }
        queued
    }

    /// Ends an ask that exceeded the single-message offer limit immediately
    /// without entering approval custody or any fallback path.
    pub(crate) fn finish_too_large<Response>(
        self,
        bytes: usize,
        maximum: usize,
        responder: agent_client_protocol::Responder<Response>,
        response_guard: crate::approval_response_barrier::PermissionResponseGuard,
        callback_claims: &crate::provider_callback_claims::ProviderCallbackClaims,
        cancelled: impl Fn() -> Response,
    ) -> Result<(), agent_client_protocol::Error>
    where
        Response: agent_client_protocol::JsonRpcResponse,
    {
        self.finish_immediately(
            on_too_large_ask(bytes, maximum),
            responder,
            response_guard,
            callback_claims,
            cancelled,
        )
    }

    /// Ends an ask whose shape or rule cannot be shown immediately with the
    /// true reason, without entering approval custody or cancelling the turn.
    pub(crate) fn finish_unshowable<Response>(
        self,
        uncarriable: &UncarriableAsk,
        responder: agent_client_protocol::Responder<Response>,
        response_guard: crate::approval_response_barrier::PermissionResponseGuard,
        callback_claims: &crate::provider_callback_claims::ProviderCallbackClaims,
        cancelled: impl Fn() -> Response,
    ) -> Result<(), agent_client_protocol::Error>
    where
        Response: agent_client_protocol::JsonRpcResponse,
    {
        let reason = on_unshowable_ask(self.kind, uncarriable);
        tracing::warn!(
            kind = ?self.kind,
            provider_session_id = %self.run.provider_session_id,
            reason = %uncarriable,
            "ask cannot be shown to a person; answered with reason without cancelling turn"
        );
        self.finish_immediately(
            reason,
            responder,
            response_guard,
            callback_claims,
            cancelled,
        )
    }

    pub(crate) fn for_permission(
        request: &agent_client_protocol::schema::v1::RequestPermissionRequest,
        incarnation: OwnerIncarnation,
        generation: SessionGeneration,
        carriers: NoAnswerCarriers,
        sink: Option<Arc<dyn UnansweredAskSink>>,
    ) -> Self {
        let title = request
            .tool_call
            .fields
            .title
            .as_deref()
            .or(request.tool_call.fields.name.as_deref())
            .unwrap_or("Agent permission request");
        Self::new(
            AskingRun {
                provider_session_id: request.session_id.0.to_string(),
                incarnation,
                generation,
            },
            UnansweredAskKind::Permission,
            title,
            carriers,
            sink,
        )
    }

    pub(crate) fn finish_too_large_permission(
        self,
        bytes: usize,
        maximum: usize,
        responder: agent_client_protocol::Responder<
            agent_client_protocol::schema::v1::RequestPermissionResponse,
        >,
        response_guard: crate::approval_response_barrier::PermissionResponseGuard,
        callback_claims: &crate::provider_callback_claims::ProviderCallbackClaims,
    ) -> Result<(), agent_client_protocol::Error> {
        self.finish_too_large(
            bytes,
            maximum,
            responder,
            response_guard,
            callback_claims,
            || {
                agent_client_protocol::schema::v1::RequestPermissionResponse::new(
                    agent_client_protocol::schema::v1::RequestPermissionOutcome::Cancelled,
                )
            },
        )
    }

    pub(crate) fn finish_unshowable_permission(
        self,
        uncarriable: &UncarriableAsk,
        responder: agent_client_protocol::Responder<
            agent_client_protocol::schema::v1::RequestPermissionResponse,
        >,
        response_guard: crate::approval_response_barrier::PermissionResponseGuard,
        callback_claims: &crate::provider_callback_claims::ProviderCallbackClaims,
    ) -> Result<(), agent_client_protocol::Error> {
        self.finish_unshowable(
            uncarriable,
            responder,
            response_guard,
            callback_claims,
            || {
                agent_client_protocol::schema::v1::RequestPermissionResponse::new(
                    agent_client_protocol::schema::v1::RequestPermissionOutcome::Cancelled,
                )
            },
        )
    }
}

/// A count to report once the harness lock is released.
#[must_use = "the endpoint's sink waits for every change"]
pub(super) struct OpenAskReport {
    sink: Option<Arc<dyn UnansweredAskSink>>,
    count: OpenAskCount,
}

impl OpenAskReport {
    pub(super) fn send(self) {
        if let Some(sink) = self.sink {
            sink.open_asks_changed(self.count);
        }
    }
}

/// The open asks of every run, counted under the harness lock.
#[derive(Default)]
pub(super) struct OpenAskCounts {
    by_run: BTreeMap<AskingRun, usize>,
    last_order: u64,
}

impl OpenAskCounts {
    pub(super) fn opened(&mut self, ask: &OpenAsk) -> OpenAskReport {
        let open = self.by_run.get(&ask.run).copied().unwrap_or(0) + 1;
        self.report(ask, open)
    }

    /// The agent no longer waits for `ask`. Call it once for each opened ask.
    pub(super) fn closed(&mut self, ask: &OpenAsk) -> OpenAskReport {
        let open = self
            .by_run
            .get(&ask.run)
            .copied()
            .unwrap_or(0)
            .saturating_sub(1);
        self.report(ask, open)
    }

    fn report(&mut self, ask: &OpenAsk, open: usize) -> OpenAskReport {
        if open == 0 {
            self.by_run.remove(&ask.run);
        } else {
            self.by_run.insert(ask.run.clone(), open);
        }
        self.last_order += 1;
        OpenAskReport {
            sink: ask.sink.clone(),
            count: OpenAskCount {
                run: ask.run.clone(),
                open,
                order: self.last_order,
            },
        }
    }
}
