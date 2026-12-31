//! Native message composition with explicit delivery and retained partial effects.
mod resume_quarantine;
mod saved_permissions;
use crate::NativeControlBackend;
use crate::message_effect_state::MessageEffects;
use crate::message_effect_state::NativeFailureKind;
use crate::message_effect_state::NativeMessageFailure;
use codex_native_integration::StoredThreadCatalog;
use codex_native_integration::{
    NativeConnectionError, NativeOperation, NativePayloadSchemas, NativeProtocolConnection,
};
use collaboration_contracts::LoadPolicy;
use collaboration_protocol::DeliveryRejectionReason as Reason;
use collaboration_protocol::{
    AcceptedResumeEffect, ChannelDescription, CodexGeneration, EndpointDescription,
    MessageDelivery, MessageInputKind, MessageRepresentation, MessageText,
    NativeDeliveryFailureCause, NativeInputDisposition, NativeInputOperation, NativeSendAcceptance,
    NativeSendReceipt, NonEmptyText, RenderedMessage, SessionRef, UuidIdentity,
};
pub(crate) use resume_quarantine::ResumeQuarantine;
use resume_quarantine::ResumeState;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub(crate) use crate::native_thread_status::NativeThreadStatus;
use crate::native_thread_status::{missing_not_loaded, thread_status};

pub(crate) struct NativeThreadSnapshot {
    pub status: NativeThreadStatus,
}

pub(crate) enum NativeThreadStatusReadError {
    Missing,
    Rejected { code: i64, native: Option<Value> },
    LocalRejection(NativeDeliveryFailureCause),
    Unavailable,
    InvalidResponse,
}

pub(crate) async fn read_native_thread_status(
    connection: &mut NativeProtocolConnection,
    schemas: &NativePayloadSchemas,
    thread_id: &str,
    deadline: tokio::time::Instant,
    retired: &CancellationToken,
) -> Result<NativeThreadSnapshot, NativeThreadStatusReadError> {
    if retired.is_cancelled() || tokio::time::Instant::now() >= deadline {
        return Err(NativeThreadStatusReadError::Unavailable);
    }
    let response = tokio::select! {
        biased;
        () = retired.cancelled() => {
            return Err(NativeThreadStatusReadError::Unavailable);
        }
        response = tokio::time::timeout_at(
            deadline,
            connection.request_validated(
                schemas,
                NativeOperation::ReadThread,
                json!({"threadId":thread_id,"includeTurns":false}),
            ),
        ) => match response {
            Ok(response) => response,
            Err(_) => return Err(NativeThreadStatusReadError::Unavailable),
        }
    };

    let response = match response {
        Ok(response) => response,
        Err(NativeConnectionError::Rejected { code }) => {
            let native = connection.take_last_rejection();
            if missing_not_loaded(code, native.as_ref(), thread_id) {
                return Err(NativeThreadStatusReadError::Missing);
            }
            return Err(NativeThreadStatusReadError::Rejected { code, native });
        }
        Err(NativeConnectionError::InvalidInput) => {
            return Err(NativeThreadStatusReadError::LocalRejection(
                NativeDeliveryFailureCause::InvalidNativeRequest,
            ));
        }
        Err(
            NativeConnectionError::Unavailable | NativeConnectionError::UnavailableWithCause(_),
        ) => {
            return Err(NativeThreadStatusReadError::LocalRejection(
                NativeDeliveryFailureCause::NativeRequestUnavailable,
            ));
        }
        Err(_) => return Err(NativeThreadStatusReadError::Unavailable),
    };

    let status =
        thread_status(&response, thread_id).ok_or(NativeThreadStatusReadError::InvalidResponse)?;
    Ok(NativeThreadSnapshot { status })
}

pub struct NativeMessageRequest<'a> {
    pub params: NativeMessageParams,
    pub id: Value,
    pub service_id: &'a UuidIdentity,
    pub backend: &'a NativeControlBackend,
    pub endpoints: &'a [EndpointDescription],
    pub held_connection: Option<&'a mut NativeProtocolConnection>,
    pub attempt_deadline: Option<tokio::time::Instant>,
}

pub struct NativeMessageParams {
    pub target: SessionRef,
    pub generation: CodexGeneration,
    pub body: NativeMessageBody,
    pub delivery: MessageDelivery,
    pub client_user_message_id: Option<NonEmptyText>,
}

pub enum NativeMessageBody {
    PreparedPush(MessageText),
}

fn render_native_message(body: &NativeMessageBody) -> RenderedMessage {
    match body {
        NativeMessageBody::PreparedPush(line) => RenderedMessage {
            text: line.as_str().to_owned(),
            kind: MessageInputKind::Agent,
            representation: MessageRepresentation::DeclaredAgentText,
        },
    }
}

pub enum NativeMessageOutcome {
    Accepted(NativeSendReceipt),
    Failed(NativeMessageFailure),
}

#[path = "native_delivery_observer.rs"]
pub(crate) mod observer;

#[cfg(feature = "test-support")]
pub async fn dispatch_message(request: NativeMessageRequest<'_>) -> NativeMessageOutcome {
    dispatch_with_holder(
        request,
        None,
        LoadPolicy::MayLoad,
        &ResumeQuarantine::default(),
    )
    .await
}

pub(crate) async fn dispatch_with_holder(
    mut request: NativeMessageRequest<'_>,
    holder: Option<&crate::UnmaterializedThreadHolder>,
    load_policy: LoadPolicy,
    quarantine: &ResumeQuarantine,
) -> NativeMessageOutcome {
    let deadline = request
        .attempt_deadline
        .unwrap_or_else(|| tokio::time::Instant::now() + std::time::Duration::from_secs(30));
    let mut effects = MessageEffects::new(request.id);
    let params = request.params;
    if &params.target.endpoint.service_id != request.service_id {
        return NativeMessageOutcome::Failed(
            effects.failure(NativeFailureKind::WrongService, "inspect"),
        );
    }
    let Some(endpoint) = request
        .endpoints
        .iter()
        .find(|e| e.endpoint == params.target.endpoint)
    else {
        return NativeMessageOutcome::Failed(
            effects.failure(NativeFailureKind::EndpointNotFound, "inspect"),
        );
    };
    let backend = request.backend;
    if backend.endpoint != params.target.endpoint {
        return NativeMessageOutcome::Failed(effects.local_rejection(
            "nativeAdmission",
            "inspect",
            NativeDeliveryFailureCause::BackendEndpointMismatch,
            collaboration_contracts::UnsentCause::for_rejection(
                collaboration_protocol::DeliveryRejectionReason::UnsupportedCapability,
            ),
        ));
    }
    let Ok(admission) = backend.gate.acquire() else {
        return NativeMessageOutcome::Failed(
            effects.failure(NativeFailureKind::Unavailable, "inspect"),
        );
    };
    if admission.generation() != &params.generation {
        return NativeMessageOutcome::Failed(
            effects.failure(NativeFailureKind::StaleGeneration, "inspect"),
        );
    }
    let Some(schemas) = admission.schemas() else {
        return NativeMessageOutcome::Failed(effects.local_rejection(
            "nativeAdmission",
            "inspect",
            NativeDeliveryFailureCause::NativeSchemaUnavailable,
            collaboration_contracts::UnsentCause::for_rejection(
                collaboration_protocol::DeliveryRejectionReason::UnsupportedCapability,
            ),
        ));
    };
    let advertised = endpoint.channels.iter().any(|c| matches!(c, ChannelDescription::NativeCodex { schema_digest: Some(d), generation: Some(g), .. } if g == admission.generation() && String::from(d.clone()) == schemas.schema_digest()));
    if !advertised {
        return NativeMessageOutcome::Failed(effects.local_rejection(
            "nativeAdmission",
            "inspect",
            NativeDeliveryFailureCause::NativeSchemaMismatch,
            collaboration_contracts::UnsentCause::for_rejection(
                collaboration_protocol::DeliveryRejectionReason::UnsupportedCapability,
            ),
        ));
    }
    let rendered = render_native_message(&params.body);
    let correlation = match &params.client_user_message_id {
        Some(id) => String::from(id.clone()),
        None => match crate::new_service_uuid() {
            Ok(id) => String::from(id),
            Err(_) => {
                return NativeMessageOutcome::Failed(
                    effects.failure(NativeFailureKind::Unavailable, "inspect"),
                );
            }
        },
    };
    effects.correlation = Some(correlation.clone());
    let retired = admission.retirement();
    if retired.is_cancelled() || tokio::time::Instant::now() >= deadline {
        return NativeMessageOutcome::Failed(
            effects.failure(NativeFailureKind::Unavailable, "inspect"),
        );
    }
    let held = request.held_connection.is_some();
    let mut opened_connection = None;
    if !held {
        let connection = tokio::time::timeout_at(deadline, async {
            tokio::select! {
                biased;
                _ = retired.cancelled() => Err(NativeConnectionError::Unavailable),
                result = NativeProtocolConnection::connect(admission.backend_path()) => result,
            }
        })
        .await
        .unwrap_or(Err(NativeConnectionError::Unavailable));
        let Ok(connection) = connection else {
            return NativeMessageOutcome::Failed(
                effects.failure(NativeFailureKind::Unavailable, "inspect"),
            );
        };
        opened_connection = Some(connection);
    }
    let connection = match request.held_connection.take() {
        Some(connection) => connection,
        None => match opened_connection.as_mut() {
            Some(connection) => connection,
            None => {
                return NativeMessageOutcome::Failed(
                    effects.failure(NativeFailureKind::Unavailable, "inspect"),
                );
            }
        },
    };
    let mut session = MessageSession {
        deadline,
        connection,
        schemas,
        retired,
        effects,
    };
    let target_id = String::from(params.target.session_id.clone());
    let delivery_context = NativeMessageDeliveryContext {
        thread_id: &target_id,
        params: &params,
        correlation: &correlation,
        held_unmaterialized: held,
        quarantine,
        load_policy,
        home: &backend.codex_home,
        holder,
    };
    let result = session.deliver(&delivery_context).await;
    let acceptance = match result {
        Ok(value) => value,
        Err(value) => return NativeMessageOutcome::Failed(value),
    };
    let Ok(correlation) = NonEmptyText::try_from(correlation) else {
        return NativeMessageOutcome::Failed(
            session
                .effects
                .failure(NativeFailureKind::OutcomeUnknown, "start"),
        );
    };
    let resume_effect = if session.effects.resume == "accepted" {
        AcceptedResumeEffect::Accepted
    } else {
        AcceptedResumeEffect::NotRequested
    };
    let MessageSession {
        schemas, retired, ..
    } = session;
    let receipt = NativeSendReceipt {
        target: params.target,
        generation: params.generation,
        input_kind: rendered.kind,
        representation: rendered.representation,
        client_user_message_id: correlation,
        resume_effect,
        permission_differences: Vec::new(),
        acceptance,
    };
    if let (Some(holder), Some(connection)) = (holder, opened_connection) {
        observer::track_start(holder, &receipt, connection, schemas, retired);
    }
    NativeMessageOutcome::Accepted(receipt)
}

struct MessageSession<'a> {
    deadline: tokio::time::Instant,
    connection: &'a mut NativeProtocolConnection,
    schemas: Arc<NativePayloadSchemas>,
    retired: CancellationToken,
    effects: MessageEffects,
}

struct NativeMessageDeliveryContext<'a> {
    thread_id: &'a str,
    params: &'a NativeMessageParams,
    correlation: &'a str,
    held_unmaterialized: bool,
    quarantine: &'a ResumeQuarantine,
    load_policy: LoadPolicy,
    home: &'a std::path::Path,
    holder: Option<&'a crate::UnmaterializedThreadHolder>,
}

impl MessageSession<'_> {
    async fn call(
        &mut self,
        operation: NativeOperation,
        params: Value,
        stage: &'static str,
    ) -> Result<Value, NativeMessageFailure> {
        if self.retired.is_cancelled() || tokio::time::Instant::now() >= self.deadline {
            return Err(self.effects.failure(NativeFailureKind::Unavailable, stage));
        }
        let resume_id = if stage == "resume" {
            params
                .get("threadId")
                .and_then(Value::as_str)
                .map(str::to_owned)
        } else {
            None
        };
        let mutation = matches!(stage, "resume" | "start" | "steer" | "queue");
        if stage == "resume" {
            self.effects.resume = "unknown";
        } else if mutation {
            self.effects.submission = "unknown";
        }
        let result = tokio::time::timeout_at(self.deadline, async { tokio::select! {
            biased;
            result = self.connection.request_validated(&self.schemas, operation, params) => result,
            _ = self.retired.cancelled() => Err(NativeConnectionError::OutcomeUnknown),
        }}).await.unwrap_or(Err(NativeConnectionError::OutcomeUnknown));
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                let kind = match error {
                    NativeConnectionError::Rejected { code } => {
                        if stage == "resume" {
                            self.effects.resume = "rejected";
                        } else if mutation {
                            self.effects.submission = "rejected";
                        }
                        let native = self.connection.take_last_rejection();
                        if stage == "resume"
                            && let Some(id) = resume_id
                        {
                            if missing_not_loaded(code, native.as_ref(), &id) {
                                return Err(self.effects.failure(
                                    NativeFailureKind::ThreadMissingOrUnmaterialized,
                                    stage,
                                ));
                            }
                            if code == -32600
                                && native
                                    .as_ref()
                                    .and_then(|e| e.get("message").and_then(Value::as_str))
                                    == Some(
                                        format!("thread {id} already has an active writer")
                                            .as_str(),
                                    )
                            {
                                return Err(self.effects.not_submitted(
                                    stage,
                                    Reason::LiveElsewhere,
                                    "Codex thread already has an active writer",
                                ));
                            }
                        }
                        return Err(self.effects.native_rejection(
                            operation.method_name(),
                            stage,
                            code,
                            native.as_ref(),
                        ));
                    }
                    NativeConnectionError::InvalidInput
                    | NativeConnectionError::Unavailable
                    | NativeConnectionError::UnavailableWithCause(_) => {
                        if stage == "resume" {
                            self.effects.resume = "notRequested";
                        } else if mutation {
                            self.effects.submission = "notDispatched";
                        }
                        let cause = if matches!(error, NativeConnectionError::InvalidInput) {
                            NativeDeliveryFailureCause::InvalidNativeRequest
                        } else {
                            NativeDeliveryFailureCause::NativeRequestUnavailable
                        };
                        return Err(self.effects.local_rejection(operation.method_name(), stage, cause, collaboration_contracts::UnsentCause::for_rejection(collaboration_protocol::DeliveryRejectionReason::UnsupportedCapability)));
                    }
                    _ if mutation => NativeFailureKind::OutcomeUnknown,
                    _ => NativeFailureKind::Unavailable,
                };
                Err(self.effects.failure(kind, stage))
            }
        }
    }
    async fn read_thread_status(
        &mut self,
        id: &str,
    ) -> Result<NativeThreadSnapshot, NativeMessageFailure> {
        match read_native_thread_status(
            self.connection,
            self.schemas.as_ref(),
            id,
            self.deadline,
            &self.retired,
        )
        .await
        {
            Ok(snapshot) => Ok(snapshot),
            Err(NativeThreadStatusReadError::Missing) => Err(self
                .effects
                .failure(NativeFailureKind::ThreadMissingOrUnmaterialized, "inspect")),
            Err(NativeThreadStatusReadError::Rejected { code, native }) => Err(self
                .effects
                .native_rejection("thread/read", "inspect", code, native.as_ref())),
            Err(NativeThreadStatusReadError::LocalRejection(cause)) => {
                Err(self.effects.local_rejection(
                    "thread/read",
                    "inspect",
                    cause,
                    collaboration_contracts::UnsentCause::for_rejection(
                        collaboration_protocol::DeliveryRejectionReason::UnsupportedCapability,
                    ),
                ))
            }
            Err(NativeThreadStatusReadError::Unavailable) => Err(self
                .effects
                .failure(NativeFailureKind::Unavailable, "inspect")),
            Err(NativeThreadStatusReadError::InvalidResponse) => Err(self.effects.local_rejection(
                "thread/read",
                "inspect",
                NativeDeliveryFailureCause::InvalidThreadResponse,
                collaboration_contracts::UnsentCause::ProcessingFailure,
            )),
        }
    }
    async fn read_active_turn_id(&mut self, id: &str) -> Result<String, NativeMessageFailure> {
        let result = self
            .call(
                NativeOperation::ListTurns,
                json!({
                    "threadId":id,
                    "limit":1,
                    "sortDirection":"desc",
                    "itemsView":"notLoaded"
                }),
                "inspect",
            )
            .await?;
        result
            .get("data")
            .and_then(Value::as_array)
            .and_then(|turns| turns.first())
            .filter(|turn| turn.get("status").and_then(Value::as_str) == Some("inProgress"))
            .and_then(|turn| turn.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| {
                self.effects.local_rejection(
                    "thread/turns/list",
                    "steer",
                    NativeDeliveryFailureCause::MissingActiveTurn,
                    collaboration_contracts::UnsentCause::for_rejection(
                        collaboration_protocol::DeliveryRejectionReason::UnsupportedCapability,
                    ),
                )
            })
    }
    async fn deliver(
        &mut self,
        request: &NativeMessageDeliveryContext<'_>,
    ) -> Result<NativeSendAcceptance, NativeMessageFailure> {
        let state = request
            .quarantine
            .for_thread(&request.params.generation, request.thread_id);
        let mut readback = state.lock().await;
        let thread_snapshot = if request.held_unmaterialized {
            None
        } else {
            Some(self.read_thread_status(request.thread_id).await?)
        };
        let rendered = render_native_message(&request.params.body);
        let input = [json!({"type":"text","text":rendered.text})];
        let status = thread_snapshot
            .as_ref()
            .map_or(NativeThreadStatus::Idle, |snapshot| snapshot.status);
        if status == NativeThreadStatus::NotLoaded {
            *readback = ResumeState::Clear;
        } else if *readback == ResumeState::Mismatched {
            return Err(self.permission_mismatch());
        }
        if status == NativeThreadStatus::NotLoaded && request.load_policy == LoadPolicy::LoadedOnly
        {
            return Err(self.effects.failure(NativeFailureKind::NotLoaded, "start"));
        }
        if request.params.delivery == MessageDelivery::Steer && status != NativeThreadStatus::Active
        {
            return Err(self
                .effects
                .failure(NativeFailureKind::NoActiveTurn, "steer"));
        }
        if status == NativeThreadStatus::Other {
            return Err(self
                .effects
                .failure(NativeFailureKind::Unavailable, "inspect"));
        }
        let queue = request.params.delivery == MessageDelivery::Queue;
        let supports_queue = self.schemas.supports_operation(NativeOperation::QueueAdd);
        if queue && !supports_queue && status == NativeThreadStatus::Active {
            return Err(self.effects.not_submitted(
                "queue",
                Reason::QueueUnsupported,
                "Codex thread is busy and this app-server does not support queueing into an active turn",
            ));
        }
        if queue && supports_queue && status != NativeThreadStatus::NotLoaded {
            drop(readback);
            let result = self
                .call(
                    NativeOperation::QueueAdd,
                    json!({"threadId":request.thread_id,"input":input,"clientUserMessageId":request.correlation}),
                    "queue",
                )
                .await?;
            let submission_id = self.receipt_id(&result, "/queuedSubmission/id", "queue")?;
            return Ok(NativeSendAcceptance::QueueAccepted { submission_id });
        }
        if status == NativeThreadStatus::Active {
            drop(readback);
            let turn = self.read_active_turn_id(request.thread_id).await?;
            let result = self.call(NativeOperation::SteerTurn, json!({"threadId":request.thread_id,"expectedTurnId":turn,"input":input,"clientUserMessageId":request.correlation}), "steer").await?;
            let turn_id = self.receipt_id(&result, "/turnId", "steer")?;
            if String::from(turn_id.clone()) != turn {
                return Err(self
                    .effects
                    .failure(NativeFailureKind::OutcomeUnknown, "steer"));
            }
            return Ok(NativeSendAcceptance::SteerAccepted {
                turn_id,
                submission_id: None,
            });
        }
        let router_owned = if request.held_unmaterialized {
            true
        } else if status == NativeThreadStatus::NotLoaded || request.holder.is_some() {
            self.resume_for_start(request, status, &mut readback)
                .await?
        } else {
            false
        };
        drop(readback);
        let params = codex_native_integration::NativeInputSubmission {
            thread_id: request.thread_id,
            input: &input,
            client_user_message_id: Some(request.correlation),
        }
        .start_parameters(router_owned)
        .map_err(|_| {
            self.effects.local_rejection(
                "turn/start",
                "start",
                NativeDeliveryFailureCause::InvalidNativeRequest,
                collaboration_contracts::UnsentCause::ProcessingFailure,
            )
        })?;
        let result = self
            .call(NativeOperation::StartTurn, params, "start")
            .await?;
        Ok(NativeSendAcceptance::NativeInputAccepted {
            operation: NativeInputOperation::TurnStart,
            disposition: NativeInputDisposition::StartedOrSteered,
            turn_id: self.receipt_id(&result, "/turn/id", "start")?,
        })
    }

    fn permission_mismatch(&self) -> NativeMessageFailure {
        self.effects.not_submitted(
            "resume",
            Reason::SettingsUnresolved,
            "Codex did not restore the saved permissions",
        )
    }

    async fn resume_for_start(
        &mut self,
        request: &NativeMessageDeliveryContext<'_>,
        status: NativeThreadStatus,
        readback: &mut ResumeState,
    ) -> Result<bool, NativeMessageFailure> {
        let id = request.thread_id;
        let config = if let Some(holder) = request.holder {
            tokio::select! {
                biased;
                () = self.retired.cancelled() => None,
                result = holder.managed_thread_config(id) => result.ok(),
            }
            .ok_or_else(|| {
                self.effects
                    .failure(NativeFailureKind::Unavailable, "resume")
            })?
        } else {
            None
        };
        let router_owned = config.is_some();
        let unresolved = || {
            self.effects.not_submitted(
                "resume",
                Reason::SettingsUnresolved,
                "Saved Codex permissions could not be verified",
            )
        };
        let archived = || {
            self.effects
                .not_submitted("resume", Reason::NotResumable, "Codex thread is archived")
        };
        let saved = if status != NativeThreadStatus::NotLoaded {
            None
        } else if router_owned {
            if StoredThreadCatalog::archived_at(request.home, id)
                .await
                .map_err(|_| unresolved())?
                == Some(true)
            {
                return Err(archived());
            }
            None
        } else {
            let catalog = StoredThreadCatalog::open_for_recipient_lookup(request.home)
                .await
                .map_err(|_| unresolved())?;
            let record = catalog.resume_record(id).await;
            catalog.close().await;
            let record = record.ok().flatten().ok_or_else(unresolved)?;
            if record.archived {
                return Err(archived());
            }
            Some(saved_permissions::SavedPermissions::parse(id, record).ok_or_else(unresolved)?)
        };
        let params = saved.as_ref().map_or_else(
            || observer::resume_params(id, config),
            |policy| policy.params.clone(),
        );
        let response = self
            .call(NativeOperation::ResumeThread, params, "resume")
            .await?;
        self.effects.resume = "accepted";
        if saved.is_some_and(|policy| !policy.matches(&response)) {
            // Unsubscribe can succeed while the thread is still loaded. Mark
            // it first so even cancellation during cleanup leaves it blocked.
            *readback = ResumeState::Mismatched;
            if self
                .schemas
                .supports_operation(NativeOperation::UnsubscribeThread)
            {
                let _ = self
                    .call(
                        NativeOperation::UnsubscribeThread,
                        json!({"threadId":id}),
                        "unsubscribe",
                    )
                    .await;
            }
            return Err(self.permission_mismatch());
        }
        use provider_session_machines::native_scheduled_prompt::NativeResumeObservation;
        let resumed = crate::native_thread_status::resume_status(Ok(response), id);
        if !matches!(resumed, NativeResumeObservation::IdleNoInProgressTurn) {
            return Err(self
                .effects
                .failure(NativeFailureKind::Unavailable, "resume"));
        }
        Ok(router_owned)
    }

    fn receipt_id(
        &self,
        result: &Value,
        pointer: &str,
        stage: &str,
    ) -> Result<NonEmptyText, NativeMessageFailure> {
        result
            .pointer(pointer)
            .and_then(Value::as_str)
            .and_then(|id| NonEmptyText::try_from(id.to_owned()).ok())
            .ok_or_else(|| {
                self.effects
                    .failure(NativeFailureKind::OutcomeUnknown, stage)
            })
    }
}
