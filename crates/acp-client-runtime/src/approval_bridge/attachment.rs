//! Custody attachment, local session-binding table, and ended-event emission for ACP connections.

use std::{
    collections::HashMap,
    num::NonZeroU64,
    sync::{Arc, Mutex, PoisonError},
};

use agent_client_protocol::{
    Agent, ConnectionTo, RequestCancellation, schema::v1::RequestId as AcpRequestId,
};
use provider_session_machines::{
    SessionGeneration, session_owner::OwnerIncarnation, session_turn_machine::TurnId,
};
use router_clock::RuntimeClock;
use switchboard_approval_ports::{
    ApprovalCustodyPort, ApprovalScope, ApprovalTurnId, HarnessApprovalValues,
    LocalSessionBindingId, MacWaitCause, ProviderAskOffer, WaitingRequestId,
};
use uuid::{ContextV7, Timestamp, Uuid};
use workspace_ids::RequestId;

use super::{
    AcpApprovalHarness, AskingRun, NoAnswerCarriers, PendingAgentResponder, TurnWaitKey,
    UnansweredAskSink, handover::WaitClaimHandle, unanswered_ask::OpenAsk,
};
use crate::{
    approval_response_barrier::PermissionResponseGuard,
    provider_callback_claims::ProviderCallbackClaims,
};

/// Shared Host-injected attachment wiring ACP harnesses to Mac approval custody.
#[derive(Clone)]
pub struct AcpApprovalCustodyAttachment {
    custody: Arc<dyn ApprovalCustodyPort + Send + Sync>,
    harness: Arc<AcpApprovalHarness>,
    values: Arc<HarnessApprovalValues>,
    clock: Arc<dyn RuntimeClock>,
    uuid_context: Arc<Mutex<ContextV7>>,
    session_bindings: Arc<Mutex<HashMap<String, LocalSessionBindingId>>>,
    /// Outermost lock strictly serializing `register_wait + admit_ask` against `emit_*`
    /// cancellation/lifecycle events so no `admit_ask` can ever race past `emit_turn_stopped`.
    admission_order: Arc<Mutex<()>>,
    /// Corrects programs that show an ask without an answer as a refusal. Only
    /// an endpoint's view has one.
    unanswered_asks: Option<Arc<dyn UnansweredAskSink>>,
}

impl AcpApprovalCustodyAttachment {
    #[must_use]
    pub fn new(
        custody: Arc<dyn ApprovalCustodyPort + Send + Sync>,
        harness: Arc<AcpApprovalHarness>,
        values: Arc<HarnessApprovalValues>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            custody,
            harness,
            values,
            clock,
            uuid_context: Arc::new(Mutex::new(ContextV7::new())),
            session_bindings: Arc::new(Mutex::new(HashMap::new())),
            admission_order: Arc::new(Mutex::new(())),
            unanswered_asks: None,
        }
    }

    fn lock_admission(&self) -> std::sync::MutexGuard<'_, ()> {
        self.admission_order
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Associates a provider session ID with the session owner's live `LocalSessionBindingId`.
    pub fn register_local_session_binding(
        &self,
        provider_session_id: String,
        binding: LocalSessionBindingId,
    ) {
        self.session_bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(provider_session_id, binding);
    }

    /// Retires the binding for a provider session if it still matches `binding`.
    pub fn retire_local_session_binding(
        &self,
        provider_session_id: &str,
        binding: &LocalSessionBindingId,
    ) {
        let mut bindings = self
            .session_bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if bindings.get(provider_session_id) == Some(binding) {
            bindings.remove(provider_session_id);
        }
    }

    #[must_use]
    pub fn local_session_binding(
        &self,
        provider_session_id: &str,
    ) -> Option<LocalSessionBindingId> {
        self.session_bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(provider_session_id)
            .cloned()
    }

    #[must_use]
    pub fn harness(&self) -> &Arc<AcpApprovalHarness> {
        &self.harness
    }

    /// Creates an endpoint-scoped view sharing the same custody service and harness while owning
    /// an independent `provider_session_id -> LocalSessionBindingId` table so two provider
    /// endpoints issuing the same `provider_session_id` never collide.
    #[must_use]
    pub fn for_endpoint(&self, unanswered_asks: Arc<dyn UnansweredAskSink>) -> Self {
        Self {
            custody: Arc::clone(&self.custody),
            harness: Arc::clone(&self.harness),
            values: Arc::clone(&self.values),
            clock: Arc::clone(&self.clock),
            uuid_context: Arc::clone(&self.uuid_context),
            session_bindings: Arc::new(Mutex::new(HashMap::new())),
            admission_order: Arc::clone(&self.admission_order),
            unanswered_asks: Some(unanswered_asks),
        }
    }

    #[must_use]
    pub fn for_connection(&self, no_answer_carriers: NoAnswerCarriers) -> ConnectionApprovalScope {
        ConnectionApprovalScope {
            connection_id: self.harness.allocate_connection_id(),
            attachment: self.clone(),
            no_answer_carriers,
        }
    }

    fn mint_local_nonce(&self) -> RequestId {
        let now = self.clock.utc_now();
        let secs = u64::try_from(now.timestamp()).unwrap_or(0);
        let nanos = now.timestamp_subsec_nanos();
        let ctx = self
            .uuid_context
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let raw = Uuid::new_v7(Timestamp::from_unix(&*ctx, secs, nanos))
            .hyphenated()
            .to_string();
        RequestId::try_from(raw).unwrap_or_else(|_| fallback_request_id())
    }
}

#[cold]
#[expect(
    clippy::expect_used,
    reason = "constant fallback is a validated lowercase RFC UUIDv7 literal"
)]
fn fallback_request_id() -> RequestId {
    RequestId::try_from("01900000-0000-7000-8000-000000000001".to_owned())
        .expect("static UUIDv7 literal is valid")
}

/// Per-ACP-connection handle that admits asks and emits exact ended events to custody.
#[derive(Clone)]
pub struct ConnectionApprovalScope {
    connection_id: u64,
    attachment: AcpApprovalCustodyAttachment,
    no_answer_carriers: NoAnswerCarriers,
}

/// Proved scope for one ask admitted through an ACP connection.
pub(crate) struct AdmittedAskScope {
    pub(crate) provider_session_id: String,
    pub(crate) incarnation: OwnerIncarnation,
    pub(crate) generation: SessionGeneration,
    pub(crate) turn: TurnId,
    /// The agent's own id for the tool call the ask is about; `None` when it names none.
    pub(crate) tool_call: Option<switchboard_approval_ports::ApprovalToolCallId>,
    pub(crate) sdk_id: AcpRequestId,
    pub(crate) callback_claims: Arc<ProviderCallbackClaims>,
    pub(crate) is_batch: bool,
}

/// Outcome when `admit_translated_ask` refuses to register an ask in custody.
pub(crate) enum AdmitTranslatedAskError {
    TurnCancelled {
        responder: PendingAgentResponder,
        response_guard: PermissionResponseGuard,
    },
    /// The peer already withdrew the callback via `$/cancel_request` before custody admission.
    /// Claim and responder have already been silently retired/suppressed without replying.
    AlreadyWithdrawn,
    Unbound {
        responder: PendingAgentResponder,
        response_guard: PermissionResponseGuard,
    },
}

impl ConnectionApprovalScope {
    pub(crate) fn unanswered_ask_sink(&self) -> Option<Arc<dyn UnansweredAskSink>> {
        self.attachment.unanswered_asks.clone()
    }

    /// Admits a losslessly translated offer to custody, wiring its responder and withdrawal watcher.
    /// Atomically refuses asks whose turn has already been cancelled under the harness lock.
    pub(crate) fn admit_translated_ask(
        &self,
        admitted: AdmittedAskScope,
        offer: ProviderAskOffer,
        responder: PendingAgentResponder,
        response_guard: PermissionResponseGuard,
        request_cancellation: RequestCancellation,
        connection: &ConnectionTo<Agent>,
    ) -> Result<WaitingRequestId, Box<AdmitTranslatedAskError>> {
        let claim = WaitClaimHandle {
            sdk_id: admitted.sdk_id,
            claims: admitted.callback_claims,
            is_batch: admitted.is_batch,
        };
        if request_cancellation.is_cancelled() {
            return Err(retire_withdrawn_ask(claim, responder, response_guard));
        }
        let Some(session_binding) = self
            .attachment
            .local_session_binding(&admitted.provider_session_id)
        else {
            return Err(Box::new(AdmitTranslatedAskError::Unbound {
                responder,
                response_guard,
            }));
        };
        let Ok(turn_id) = ApprovalTurnId::parse(&admitted.turn.0.hyphenated().to_string()) else {
            return Err(Box::new(AdmitTranslatedAskError::Unbound {
                responder,
                response_guard,
            }));
        };
        let session_run = NonZeroU64::new(admitted.generation.number()).unwrap_or(NonZeroU64::MIN);
        let scope = ApprovalScope::from_admitted_turn(session_binding, session_run, turn_id);
        let title = match &offer {
            ProviderAskOffer::ProviderApproval { offer } => offer.title().as_str().to_owned(),
            ProviderAskOffer::ToolRequest { offer } => offer.title().to_owned(),
            ProviderAskOffer::ProviderQuestion { offer } => offer.prompt().as_str().to_owned(),
        };
        let nonce = self.attachment.mint_local_nonce();
        let ask = match admitted.tool_call {
            Some(tool_call) => self
                .attachment
                .values
                .admitted_tool_ask(scope, nonce, offer, tool_call),
            None => self.attachment.values.admitted_ask(scope, nonce, offer),
        };
        let waiting_request = ask.waiting_request().clone();

        let turn_key = TurnWaitKey {
            connection_id: self.connection_id,
            provider_session_id: admitted.provider_session_id,
            incarnation: admitted.incarnation,
            generation: admitted.generation,
            turn: admitted.turn,
        };

        // Hold outermost `admission_order` across peer-withdrawal fence + live-scope fence +
        // `harness.register_wait` + `custody.admit_ask` so turn cancel, generation retirement,
        // session close, peer withdrawal, and connection loss can NEVER interleave with admission.
        // Peer withdrawal ALWAYS wins over owner-scope cancellation so an already-withdrawn
        // callback is silently retired/suppressed with zero ACP replies.
        let _order = self.attachment.lock_admission();
        if request_cancellation.is_cancelled() {
            return Err(retire_withdrawn_ask(claim, responder, response_guard));
        }
        if !response_guard.scope_is_active() {
            return Err(Box::new(AdmitTranslatedAskError::TurnCancelled {
                responder,
                response_guard,
            }));
        }
        let open_ask = OpenAsk::new(
            AskingRun::from(&turn_key),
            responder.ask_kind(),
            &title,
            self.no_answer_carriers,
            self.unanswered_ask_sink(),
        );
        let watcher_cancel = self.attachment.harness.register_wait(
            waiting_request.clone(),
            turn_key,
            responder,
            Some(response_guard),
            claim,
            open_ask,
        );

        // If peer already sent $/cancel_request before admission, withdraw strictly after admit_ask
        // completes (the watcher also takes outermost `admission_order`).
        let custody = Arc::clone(&self.attachment.custody);
        let values = Arc::clone(&self.attachment.values);
        let harness = Arc::clone(&self.attachment.harness);
        let admission_order = Arc::clone(&self.attachment.admission_order);
        let watch_id = waiting_request.clone();
        let _spawned = connection.spawn(async move {
            tokio::select! {
                biased;
                () = watcher_cancel.cancelled() => {}
                () = request_cancellation.cancelled() => {
                    let _order = admission_order
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if harness.is_wait_active(&watch_id) {
                        custody.wait_ended(
                            values.wait_ended(watch_id, MacWaitCause::AgentAskWithdrawn),
                        );
                    }
                }
            }
            Ok(())
        });

        self.attachment.custody.admit_ask(ask);
        Ok(waiting_request)
    }

    /// Emits `TurnStopRequested` for every waiting request currently bound to this exact turn,
    /// serialized against `admit_translated_ask` under `admission_order`.
    pub(crate) fn emit_turn_stopped(
        &self,
        provider_session_id: &str,
        incarnation: OwnerIncarnation,
        generation: SessionGeneration,
        turn: TurnId,
    ) {
        let _order = self.attachment.lock_admission();
        let key = TurnWaitKey {
            connection_id: self.connection_id,
            provider_session_id: provider_session_id.to_owned(),
            incarnation,
            generation,
            turn,
        };
        for wait_id in self.attachment.harness.waits_for_turn(&key) {
            self.attachment.custody.wait_ended(
                self.attachment
                    .values
                    .wait_ended(wait_id, MacWaitCause::TurnStopRequested),
            );
        }
    }

    /// Emits `SessionClosed` for every waiting request bound to this session (and optional run).
    pub(crate) fn emit_session_closed(
        &self,
        provider_session_id: &str,
        incarnation: Option<OwnerIncarnation>,
        generation: Option<SessionGeneration>,
    ) {
        let _order = self.attachment.lock_admission();
        for wait_id in self.attachment.harness.waits_for_session(
            self.connection_id,
            provider_session_id,
            incarnation,
            generation,
        ) {
            self.attachment.custody.wait_ended(
                self.attachment
                    .values
                    .wait_ended(wait_id, MacWaitCause::SessionClosed),
            );
        }
    }

    /// Emits `ReplyHandleUnavailable` for every waiting request bound to a retired run generation
    /// (never projecting generation retirement to `SessionClosed`).
    pub(crate) fn emit_reply_handle_unavailable_for_run(
        &self,
        provider_session_id: &str,
        incarnation: OwnerIncarnation,
        generation: SessionGeneration,
    ) {
        let _order = self.attachment.lock_admission();
        for wait_id in self.attachment.harness.waits_for_session(
            self.connection_id,
            provider_session_id,
            Some(incarnation),
            Some(generation),
        ) {
            self.attachment
                .custody
                .reply_handle_unavailable(self.attachment.values.reply_handle_unavailable(wait_id));
        }
    }

    /// Emits `AgentConnectionLost` for every open waiting request on this connection.
    pub(crate) fn emit_connection_lost(&self) {
        let _order = self.attachment.lock_admission();
        for wait_id in self.attachment.harness.close_connection(self.connection_id) {
            self.attachment.custody.wait_ended(
                self.attachment
                    .values
                    .wait_ended(wait_id, MacWaitCause::AgentConnectionLost),
            );
        }
    }
}

fn retire_withdrawn_ask(
    claim: WaitClaimHandle,
    responder: PendingAgentResponder,
    response_guard: PermissionResponseGuard,
) -> Box<AdmitTranslatedAskError> {
    drop(response_guard);
    claim.retire_or_suppress();
    drop(responder);
    Box::new(AdmitTranslatedAskError::AlreadyWithdrawn)
}
