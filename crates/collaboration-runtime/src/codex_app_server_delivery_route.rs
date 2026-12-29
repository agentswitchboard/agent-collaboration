//! Codex app-server delivery owns native admission and its recorded effects.
use crate::EndpointDirectory;
use crate::native_message_dispatch::{
    NativeMessageBody, NativeMessageParams, NativeThreadStatus, NativeThreadStatusReadError,
    read_native_thread_status,
};
use crate::{CodexBackendDirectory, CodexBackendRefusal, CodexBackendUse};
use agent_automation::{
    CessationEvidence, NativeEffectEvidence, PreparationEffect, RouteEffectEvidence,
    SubmissionEffect,
};
use codex_acp_adapter::{HeldBindingCheckout, UnmaterializedBindingStore};
use codex_native_integration::NativeProtocolConnection;
use collaboration_contracts::AttemptEvidenceSink;
use collaboration_contracts::AttemptReconciliation;
use collaboration_contracts::AttemptReconciliationContext;
use collaboration_contracts::DeliveryContractError;
use collaboration_contracts::DeliveryFuture;
use collaboration_contracts::DeliveryPrecondition;
use collaboration_contracts::RoutePresence;
use collaboration_contracts::RouteUnavailableReason;
use collaboration_contracts::SessionDeliveryRoute;
use collaboration_protocol::{
    DeliveryCorrelationId, DeliveryRejectionReason, MachineId, MessageDelivery, MessageText,
    NativeSendAcceptance, RouterLink, SessionReachability, SessionRef, UuidIdentity,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

const BACKEND_UNAVAILABLE: &str = "Native backend unavailable";

pub struct CodexAppServerDeliveryRoute {
    service_id: UuidIdentity,
    endpoints: EndpointDirectory,
    servers: Arc<dyn CodexBackendDirectory>,
    holder: std::sync::Arc<crate::UnmaterializedThreadHolder>,
}

struct NativeRouteDeliveryRequest {
    target: SessionRef,
    body: NativeMessageBody,
    mode: MessageDelivery,
    precondition: DeliveryPrecondition,
    correlation: DeliveryCorrelationId,
    attempt: agent_automation::AttemptId,
}

impl CodexAppServerDeliveryRoute {
    #[must_use]
    pub fn new(
        service_id: UuidIdentity,
        endpoints: EndpointDirectory,
        servers: impl Into<Arc<dyn CodexBackendDirectory>>,
        holder: std::sync::Arc<crate::UnmaterializedThreadHolder>,
    ) -> Self {
        Self {
            service_id,
            endpoints,
            servers: servers.into(),
            holder,
        }
    }

    /// Writes Host-composed text (an inbox notice or a wake line) into a Codex thread.
    /// It keeps every native admission, held-thread and outcome rule of `deliver`, and
    /// skips only the prepared-push link check because this text names no pushed message.
    /// Nothing durable records the attempt: the inbox claim that asked for it does.
    pub async fn deliver_host_text(
        &self,
        target: SessionRef,
        text: MessageText,
        mode: MessageDelivery,
        correlation: DeliveryCorrelationId,
        attempt: agent_automation::AttemptId,
    ) -> Result<collaboration_contracts::NativeDeliveryResult, DeliveryContractError> {
        self.deliver_native(
            NativeRouteDeliveryRequest {
                target,
                body: NativeMessageBody::PreparedPush(text),
                mode,
                precondition: DeliveryPrecondition::Unpinned,
                correlation,
                attempt,
            },
            &collaboration_contracts::UnstoredAttemptEvidenceSink,
        )
        .await
    }

    async fn deliver_native(
        &self,
        request: NativeRouteDeliveryRequest,
        sink: &dyn AttemptEvidenceSink,
    ) -> Result<collaboration_contracts::NativeDeliveryResult, DeliveryContractError> {
        let unavailable = |reason: &str| {
            Ok(not_submitted(
                reason,
                true,
                collaboration_contracts::UnsentCause::Holdable {
                    otherwise: collaboration_contracts::NativeRefusalCode::NativeUnavailable,
                },
            ))
        };
        // A server that has to start first takes its time here. The time limit of this
        // attempt begins only afterwards.
        let server = self
            .servers
            .for_session(&request.target, CodexBackendUse::Dispatch)
            .await;
        let backend = match server {
            Ok(backend) => backend,
            Err(refusal) => return unavailable(&refusal.to_string()),
        };
        let Ok(admission) = backend.gate.acquire() else {
            return unavailable(BACKEND_UNAVAILABLE);
        };
        if let DeliveryPrecondition::EndpointGeneration { expected } = &request.precondition
            && expected != admission.generation()
        {
            return Ok(not_submitted(
                "staleGeneration",
                false,
                collaboration_contracts::UnsentCause::Refused(
                    collaboration_contracts::NativeRefusalCode::Rejection(
                        DeliveryRejectionReason::StaleGeneration,
                    ),
                ),
            ));
        }
        self.holder
            .restore_managed_bearer(&String::from(request.target.session_id.clone()))
            .await
            .map_err(|_| DeliveryContractError::ClientOperation)?;
        let generation = admission.generation().clone();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut effects = NativeEffectEvidence {
            permission_differences: Vec::new(),
            target: Some(request.target.clone()),
            generation: Some(generation.clone()),
            client_user_message_id: Some(request.correlation.as_str().to_owned()),
            native_turn_id: None,
            native_submission_id: None,
            allocation: PreparationEffect::NotRequested,
            resume: PreparationEffect::NotRequested,
            submission: SubmissionEffect::Dispatching,
            cessation: CessationEvidence::NotApplicable,
        };
        sink.record(RouteEffectEvidence::CodexAppServer(effects.clone()))
            .await
            .map_err(|_| DeliveryContractError::EvidencePersistence)?;
        let endpoints = self
            .endpoints
            .subscribe()
            .and_then(|subscription| subscription.snapshot())
            .map_err(|_| DeliveryContractError::ClientOperation)?
            .endpoints;
        let params = NativeMessageParams {
            target: request.target.clone(),
            generation: generation.clone(),
            body: request.body,
            delivery: request.mode,
            client_user_message_id: Some(
                request
                    .correlation
                    .as_str()
                    .to_owned()
                    .try_into()
                    .map_err(|_| DeliveryContractError::InvalidEvidence)?,
            ),
        };
        let checked_out = self
            .holder
            .checkout(&String::from(request.target.session_id.clone()));
        let (response, held_idle_submission) = match checked_out {
            HeldBindingCheckout::Ready(mut binding) => {
                let mut checkout = crate::unmaterialized_thread_holder::HeldBindingCleanup::new(
                    &self.holder,
                    &binding,
                );
                if binding.generation() != &generation {
                    checkout.finish();
                    effects.submission = SubmissionEffect::NotDispatched;
                    effects.resume = PreparationEffect::NotRequested;
                    sink.record(RouteEffectEvidence::CodexAppServer(effects))
                        .await?;
                    return Ok(not_submitted(
                        "staleGeneration",
                        false,
                        collaboration_contracts::UnsentCause::Refused(
                            collaboration_contracts::NativeRefusalCode::Rejection(
                                DeliveryRejectionReason::StaleGeneration,
                            ),
                        ),
                    ));
                }
                effects.permission_differences = binding.permission_differences().to_vec();
                sink.record(RouteEffectEvidence::CodexAppServer(effects.clone()))
                    .await?;
                let mut response = crate::native_message_dispatch::dispatch_message(
                    crate::native_message_dispatch::NativeMessageRequest {
                        params,
                        id: json!(request.attempt.as_str()),
                        service_id: &self.service_id,
                        backend: &backend,
                        endpoints: &endpoints,
                        attempt_deadline: Some(deadline),
                        held_connection: Some(binding.connection_mut()),
                    },
                )
                .await;
                if let crate::native_message_dispatch::NativeMessageOutcome::Accepted(receipt) =
                    &mut response
                {
                    receipt.permission_differences = binding.permission_differences().to_vec();
                }
                match &response {
                    crate::native_message_dispatch::NativeMessageOutcome::Accepted(receipt)
                        if matches!(
                            receipt.acceptance,
                            NativeSendAcceptance::QueueAccepted { .. }
                        ) =>
                    {
                        self.holder.restore(*binding);
                        checkout.disarm();
                    }
                    crate::native_message_dispatch::NativeMessageOutcome::Failed(failure)
                        if matches!(
                            failure
                                .response
                                .pointer("/error/data/effects/submission")
                                .and_then(Value::as_str),
                            Some("notDispatched" | "rejected")
                        ) =>
                    {
                        self.holder.restore(*binding);
                        checkout.disarm();
                    }
                    crate::native_message_dispatch::NativeMessageOutcome::Accepted(receipt) => {
                        let (connection, schemas) = binding.into_connection();
                        crate::native_message_dispatch::observer::track_start(
                            &self.holder,
                            receipt,
                            connection,
                            schemas,
                            admission.retirement(),
                        );
                        checkout.finish();
                    }
                    crate::native_message_dispatch::NativeMessageOutcome::Failed(_) => {
                        checkout.finish()
                    }
                }
                (response, true)
            }
            HeldBindingCheckout::Busy => {
                effects.submission = SubmissionEffect::NotDispatched;
                effects.resume = PreparationEffect::NotRequested;
                sink.record(RouteEffectEvidence::CodexAppServer(effects))
                    .await?;
                return Ok(not_submitted(
                    "Held session is busy",
                    true,
                    collaboration_contracts::UnsentCause::Holdable {
                        otherwise: collaboration_contracts::NativeRefusalCode::HeldSessionBusy,
                    },
                ));
            }
            HeldBindingCheckout::Missing => {
                let response = crate::native_message_dispatch::dispatch_with_holder(
                    crate::native_message_dispatch::NativeMessageRequest {
                        params,
                        id: json!(request.attempt.as_str()),
                        service_id: &self.service_id,
                        backend: &backend,
                        endpoints: &endpoints,
                        attempt_deadline: Some(deadline),
                        held_connection: None,
                    },
                    Some(&self.holder),
                )
                .await;
                (response, false)
            }
        };
        let receipt = interpret_native_response(
            &request.target,
            response,
            held_idle_submission,
            &mut effects,
        );
        if sink
            .record(RouteEffectEvidence::CodexAppServer(effects))
            .await
            .is_err()
        {
            return Ok(collaboration_contracts::NativeDeliveryResult::unknown()
                .with_reachability(SessionReachability::CodexAppServer));
        }
        Ok(receipt)
    }

    async fn inspect_thread_presence(&self, target: &SessionRef) -> RoutePresence {
        if target.endpoint != self.servers.shared().endpoint {
            return RoutePresence::NotMine;
        }
        let session_id = String::from(target.session_id.clone());
        if self.holder.contains(&session_id) {
            return RoutePresence::Running;
        }
        let server = self.servers.for_session(target, CodexBackendUse::Observe);
        let backend = match server.await {
            Ok(backend) => backend,
            // A message starts the server.
            Err(CodexBackendRefusal::NotRunning | CodexBackendRefusal::Starting) => {
                return RoutePresence::Wakeable;
            }
            Err(refusal) => {
                return RoutePresence::Unreachable {
                    reason: refusal.to_string(),
                };
            }
        };
        let Ok(admission) = backend.gate.acquire() else {
            return RoutePresence::Unreachable {
                reason: "native backend is unavailable".to_owned(),
            };
        };
        let Some(schemas) = admission.schemas() else {
            return RoutePresence::Unreachable {
                reason: "native thread/read is not supported".to_owned(),
            };
        };
        let endpoint_snapshot = self
            .endpoints
            .subscribe()
            .and_then(|subscription| subscription.snapshot());
        let endpoints = endpoint_snapshot.map_or_else(|_| Vec::new(), |found| found.endpoints);
        if !endpoints
            .iter()
            .any(|entry| entry.endpoint == target.endpoint)
        {
            return RoutePresence::Unreachable {
                reason: "Codex endpoint is not available".to_owned(),
            };
        }
        if !backend.is_published(&endpoints, &admission) {
            return RoutePresence::Unreachable {
                reason: "native thread/read schema is unavailable".to_owned(),
            };
        }

        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let retired = admission.retirement();
        let connection = tokio::time::timeout_at(deadline, async {
            tokio::select! {
                biased;
                _ = retired.cancelled() => Err(codex_native_integration::NativeConnectionError::Unavailable),
                result = NativeProtocolConnection::connect(admission.backend_path()) => result,
            }
        })
        .await
        .unwrap_or(Err(
            codex_native_integration::NativeConnectionError::Unavailable,
        ));
        let Ok(mut connection) = connection else {
            return RoutePresence::Unreachable {
                reason: "native backend is unavailable".to_owned(),
            };
        };
        let session_id = String::from(target.session_id.clone());
        match read_native_thread_status(&mut connection, &schemas, &session_id, deadline, &retired)
            .await
        {
            Ok(snapshot) if snapshot.status == NativeThreadStatus::NotLoaded => {
                RoutePresence::Wakeable
            }
            Ok(snapshot)
                if matches!(
                    snapshot.status,
                    NativeThreadStatus::Idle | NativeThreadStatus::Active
                ) =>
            {
                RoutePresence::Running
            }
            Ok(_) => RoutePresence::Unreachable {
                reason: "Codex thread status is unavailable".to_owned(),
            },
            Err(NativeThreadStatusReadError::Missing) => RoutePresence::NotFound {
                reason: "Codex thread is missing".to_owned(),
            },
            Err(
                NativeThreadStatusReadError::Rejected { .. }
                | NativeThreadStatusReadError::LocalRejection(_)
                | NativeThreadStatusReadError::Unavailable,
            ) => RoutePresence::Unreachable {
                reason: "Codex thread could not be read".to_owned(),
            },
            Err(NativeThreadStatusReadError::InvalidResponse) => RoutePresence::Unreachable {
                reason: "Codex thread status is unavailable".to_owned(),
            },
        }
    }
}

impl SessionDeliveryRoute for CodexAppServerDeliveryRoute {
    fn reachability(&self) -> SessionReachability {
        SessionReachability::CodexAppServer
    }

    fn claim(
        &self,
        target: &SessionRef,
    ) -> DeliveryFuture<'_, collaboration_contracts::NativeRouteClaim> {
        use collaboration_contracts::NativeRouteClaim;
        let unavailable = |reason: String| {
            NativeRouteClaim::unavailable(
                RouteUnavailableReason {
                    reason,
                    fix: "retry when the app-server is available".into(),
                },
                true,
                collaboration_contracts::UnsentCause::Holdable {
                    otherwise: collaboration_contracts::NativeRefusalCode::NativeUnavailable,
                },
            )
        };
        let target = target.clone();
        Box::pin(async move {
            if target.endpoint != self.servers.shared().endpoint {
                return Ok(NativeRouteClaim::not_mine());
            }
            let server = self.servers.for_session(&target, CodexBackendUse::Observe);
            Ok(match server.await {
                Ok(backend) if backend.gate.acquire().is_ok() => NativeRouteClaim::holds(),
                Ok(_) => unavailable(BACKEND_UNAVAILABLE.to_owned()),
                // The delivery starts it.
                Err(CodexBackendRefusal::NotRunning | CodexBackendRefusal::Starting) => {
                    NativeRouteClaim::holds()
                }
                Err(refusal) => unavailable(refusal.to_string()),
            })
        })
    }

    fn presence(&self, target: &SessionRef) -> DeliveryFuture<'_, RoutePresence> {
        let target = target.clone();
        Box::pin(async move { Ok(self.inspect_thread_presence(&target).await) })
    }

    fn deliver<'a>(
        &'a self,
        request: collaboration_contracts::layer_zero::DeliveryRequest,
        sink: &'a dyn AttemptEvidenceSink,
    ) -> DeliveryFuture<'a, collaboration_contracts::NativeDeliveryResult> {
        Box::pin(async move {
            let push_id = &request.payload.push_id;
            let expected_link =
                RouterLink::new(MachineId::from(self.service_id.clone()), push_id.clone())
                    .to_string();
            let line_has_expected_link =
                prepared_line_has_expected_link(request.payload.line.as_str(), &expected_link);
            if request.correlation.as_str() != push_id.as_str() || !line_has_expected_link {
                return Err(DeliveryContractError::InvalidEvidence);
            }
            self.deliver_native(
                NativeRouteDeliveryRequest {
                    target: request.target,
                    body: NativeMessageBody::PreparedPush(request.payload.line),
                    mode: request.mode,
                    precondition: request.precondition,
                    correlation: request.correlation,
                    attempt: request.attempt,
                },
                sink,
            )
            .await
        })
    }

    fn reconcile_attempt(
        &self,
        context: AttemptReconciliationContext,
    ) -> DeliveryFuture<'_, AttemptReconciliation> {
        Box::pin(async move {
            Ok(crate::codex_queue_reconciliation::reconcile(self.servers.as_ref(), context).await)
        })
    }
}

fn prepared_line_has_expected_link(line: &str, expected_link: &str) -> bool {
    if line.contains(['\n', '\r']) {
        return false;
    }
    let Some(prefix) = line.strip_suffix(expected_link) else {
        return false;
    };
    let Some((_, preview_suffix)) = prefix.split_once(" · \"") else {
        return prefix.strip_suffix(" · ").is_some();
    };
    if let Some(preview) = preview_suffix.strip_suffix("\" · ") {
        return preview_has_only_escaped_quotes(preview);
    }
    let Some(truncated) = preview_suffix.strip_suffix(") 📖 Load full message → ") else {
        return false;
    };
    let Some((preview, omitted_scalars)) = truncated.rsplit_once("…\" (+") else {
        return false;
    };
    // The formatter owns the count's source-body semantics. This route only admits
    // its exact positive decimal grammar before the exact service/push link.
    omitted_scalars
        .parse::<usize>()
        .is_ok_and(|count| count > 0 && count.to_string() == omitted_scalars)
        && preview_has_only_escaped_quotes(preview)
}

fn preview_has_only_escaped_quotes(preview: &str) -> bool {
    let mut escaped = false;
    for character in preview.chars() {
        if escaped {
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == '"' {
            return false;
        }
    }
    !escaped
}

#[path = "codex_app_server_delivery_result.rs"]
pub(crate) mod native_result;
use native_result::{interpret_native_response, not_submitted};
