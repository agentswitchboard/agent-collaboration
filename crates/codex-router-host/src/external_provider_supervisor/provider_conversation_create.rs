//! Provider conversation creation: admitted start intake, Hop 1 MCP token
//! mint/bind/revoke, and operation settlement projection.

use std::{path::PathBuf, sync::Arc};

use collaboration_contracts::AuthenticatedSessionCreator;
use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationFailureKind, ConversationOperationFailureStage,
    ConversationOperationSettlement, ConversationOperationSubmission, ProviderOperationEffect,
    ProviderOperationKind, SessionId, SessionRef, WorkspaceId,
};
use collaboration_service::PendingMcpTokenGuard;
use provider_session_machines::{
    InvalidSettingSessionDisposition,
    harness_lifecycle::{FastRequest, McpSessionAuth, OpenSetup, RequestedProviderSettings},
};
use switchboard_session_registration::{AdmittedProviderStart, PreparedRegistration};

use super::{
    ExternalProviderSupervisor, OperationFailureCause, PreparedOperation,
    ProviderConversationFuture, ProviderOperationCompletion, admitted_submission,
    effective_settings, existing_submission, failure, invalid_setting_failure,
    provider_applied_setting, provider_create_result::project_owner_create,
    provider_failed_setting, provider_session_record, runtime_failure, unavailable_failure,
};
use crate::session_owner_door::OwnerCreateFailure;

impl ExternalProviderSupervisor {
    /// Authenticated intake for a verified live parent session on this Mac.
    ///
    /// Enforces creator identity matching and full-access refusal before
    /// admitting the start through Central registration.
    pub(super) fn create_from_authenticated_session(
        &self,
        request: ConversationCreateRequest,
        creator: AuthenticatedSessionCreator,
        workspace: Option<WorkspaceId>,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        if request.created_by.session() != Some(creator.session()) {
            return Box::pin(async move {
                Err(failure(
                    ConversationOperationFailureKind::AuthenticationRequired,
                    ConversationOperationFailureStage::Validation,
                    ProviderOperationEffect::None,
                    "createdBy does not match the authenticated Hop 1 MCP session",
                    request.operation_id,
                    None,
                ))
            });
        }
        if let Ok((binding, _)) =
            self.runtime_binding(&request.endpoint, &request.operation_id, None)
            && let Some(mode) = request
                .settings
                .as_ref()
                .and_then(|settings| settings.mode.as_deref())
            && super::provider_full_access_guard::is_full_access_mode(
                binding.runtime.provider,
                mode,
            )
        {
            return Box::pin(async move {
                Err(failure(
                    ConversationOperationFailureKind::AuthenticationRequired,
                    ConversationOperationFailureStage::Validation,
                    ProviderOperationEffect::None,
                    super::provider_full_access_guard::FULL_ACCESS_REFUSAL,
                    request.operation_id,
                    None,
                ))
            });
        }
        if let Some(central) = self.inner.central_start_admission.get() {
            use switchboard_message_system::{CentralWorkNextMove, CentralWorkRefusalStatus};

            if let Err(refusal) = central.registered_link() {
                let message = if refusal.valid_move() == CentralWorkNextMove::EnrollThisMac {
                    "enroll this Mac before starting a session"
                } else if refusal.status == CentralWorkRefusalStatus::EnrollmentEnded {
                    "this Mac's enrollment ended; enroll again before starting a session"
                } else {
                    "Central's enrolled link is not ready; try again when it is connected"
                };
                return Box::pin(async move {
                    Err(failure(
                        ConversationOperationFailureKind::Unavailable,
                        ConversationOperationFailureStage::Validation,
                        ProviderOperationEffect::None,
                        message,
                        request.operation_id,
                        None,
                    ))
                });
            }
            let operation_id = request.operation_id.clone();
            let admitted = match central.admit_session_start(
                request,
                creator.session().clone(),
                workspace,
                true,
            ) {
                Ok(admitted) => admitted,
                Err(error) => {
                    return Box::pin(async move {
                        Err(failure(
                            ConversationOperationFailureKind::AuthenticationRequired,
                            ConversationOperationFailureStage::Validation,
                            ProviderOperationEffect::None,
                            error.message(),
                            operation_id,
                            None,
                        ))
                    });
                }
            };
            return self.create_admitted(admitted);
        }
        self.create_provider(request, None)
    }

    /// Internal admission yields the exact immutable create request. The
    /// public conversation DTO cannot supply this capability.
    pub(crate) fn create_admitted(
        &self,
        admitted: AdmittedProviderStart,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        Box::pin(async move {
            let operation = admitted.operation_id().clone();
            let Some(registrar) = self.inner.central_start_admission.get() else {
                return Err(unavailable_failure(operation, None));
            };
            let (request, registration) =
                registrar.prepare_start(admitted).await.map_err(|error| {
                    failure(
                        ConversationOperationFailureKind::AuthenticationRequired,
                        ConversationOperationFailureStage::Validation,
                        ProviderOperationEffect::None,
                        error.message(),
                        operation,
                        None,
                    )
                })?;
            self.create_provider(request, Some(registration)).await
        })
    }

    pub(super) fn create_provider(
        &self,
        request: ConversationCreateRequest,
        registration: Option<PreparedRegistration>,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        let operation_id = request.operation_id.clone();
        let deadline = self.admission_deadline();
        let backend = self.clone();
        self.retain_operation(operation_id, None, async move {
            let (binding, runtime) =
                backend.runtime_binding(&request.endpoint, &request.operation_id, None)?;
            // Owner, 2026-11-15: "default shodu lbe -> error force agent to ask
            // -- mode auto". A Claude or Cursor start names its mode (D1 R1).
            if request
                .settings
                .as_ref()
                .and_then(|settings| settings.mode.as_deref())
                .is_none()
            {
                return Err(failure(
                    ConversationOperationFailureKind::InvalidSetting,
                    ConversationOperationFailureStage::Validation,
                    ProviderOperationEffect::None,
                    "a mode is required: use --mode auto, or a mode this agent offers",
                    request.operation_id.clone(),
                    None,
                ));
            }
            if request
                .settings
                .as_ref()
                .and_then(|settings| settings.fast.as_deref())
                .is_some_and(|fast| fast.trim().is_empty())
            {
                return Err(failure(
                    ConversationOperationFailureKind::InvalidSetting,
                    ConversationOperationFailureStage::Validation,
                    ProviderOperationEffect::None,
                    "fast setting value must be nonempty",
                    request.operation_id.clone(),
                    None,
                ));
            }
            if let Some(mode) = request
                .settings
                .as_ref()
                .and_then(|settings| settings.mode.as_deref())
                && super::provider_full_access_guard::is_full_access_mode(
                    binding.runtime.provider,
                    mode,
                )
            {
                return Err(failure(
                    ConversationOperationFailureKind::AuthenticationRequired,
                    ConversationOperationFailureStage::Validation,
                    ProviderOperationEffect::None,
                    super::provider_full_access_guard::FULL_ACCESS_REFUSAL,
                    request.operation_id.clone(),
                    None,
                ));
            }
            // Claude in auto never starts without its work-roots hook (D1 R18).
            if request
                .settings
                .as_ref()
                .and_then(|settings| settings.mode.as_deref())
                == Some("auto")
                && let crate::provider_session_setup::session_work_roots::WorkRootsHook::Unavailable(reason) =
                    backend.work_roots_for(&binding.endpoint).hook
            {
                return Err(failure(
                    ConversationOperationFailureKind::Unavailable,
                    ConversationOperationFailureStage::Validation,
                    ProviderOperationEffect::None,
                    &format!(
                        "this agent can't start in auto: the Router's work-roots hook isn't available ({reason}); start it in a named mode, or fix the Host and restart it"
                    ),
                    request.operation_id.clone(),
                    None,
                ));
            }
            let prepared = backend
                .prepare_operation(
                    deadline,
                    request.operation_id.clone(),
                    ProviderOperationKind::ConversationCreate,
                    binding.clone(),
                    None,
                )
                .await?;
            match prepared {
                PreparedOperation::Existing(_)
                    if registration
                        .as_ref()
                        .is_some_and(PreparedRegistration::is_central_grant) =>
                {
                    Err(failure(
                        ConversationOperationFailureKind::InvalidRequest,
                        ConversationOperationFailureStage::Validation,
                        ProviderOperationEffect::None,
                        "remote create operationId was already used; a CentralGrant create requires a fresh operationId",
                        request.operation_id,
                        None,
                    ))
                }
                PreparedOperation::Existing(operation) => Ok(existing_submission(operation)),
                PreparedOperation::Admitted { snapshot, live } => {
                    let managed = registration.is_some();
                    let operation_id = request.operation_id.clone();
                    let requested_policy = request.requested_policy;
                    let endpoint = binding.endpoint;
                    let working_directory = request.working_directory;
                    let created_by = request.created_by;
                    let approver = request.approver;
                    let requested_settings = request.settings.unwrap_or_default();
                    // A session started in auto works in the Router's work
                    // roots (D1 R18); a named mode keeps only its own folders.
                    let auto = requested_settings.mode.as_deref() == Some("auto");
                    let configured_roots = if auto {
                        backend.work_roots_for(&endpoint)
                    } else {
                        crate::provider_session_setup::session_work_roots::ProviderWorkRoots::default()
                    };
                    let named_roots: Vec<PathBuf> = if auto {
                        request
                            .work_roots
                            .iter()
                            .map(|root| PathBuf::from(String::from(root.clone())))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let named_work_roots = request.work_roots;
                    let prepare_scratch = backend.inner.prepare_scratch.clone();
                    let completion_inner = Arc::clone(&backend.inner);
                    let completion_backend = backend.clone();
                    backend.spawn_operation_for_handoff(operation_id.clone(), live, async move {
                        let scratch_folder = match super::provider_session_scratch::prepare_provider_session_scratch(prepare_scratch.as_ref()).await {
                            Ok(scratch_folder) => scratch_folder,
                            Err(message) => {
                                return ProviderOperationCompletion::Failure(failure(
                                    ConversationOperationFailureKind::Unavailable,
                                    ConversationOperationFailureStage::Dispatch,
                                    ProviderOperationEffect::None,
                                    message,
                                    operation_id,
                                    None,
                                ));
                            }
                        };
                        let (mcp_session_auth, mcp_token_guard) = match &completion_inner.mcp_tokens {
                            Some(registry) => match registry.mint_pending(
                                endpoint.clone(),
                                operation_id.clone(),
                                registry.stdio_token_dir(),
                            ) {
                                Ok(pending) => {
                                    let (handle, bearer_token, stdio_token_file) =
                                        pending.into_parts();
                                    (
                                        Some(McpSessionAuth::new(
                                            bearer_token.as_str(),
                                            stdio_token_file,
                                        )),
                                        Some(PendingMcpTokenGuard::new(
                                            Arc::clone(registry),
                                            handle,
                                        )),
                                    )
                                }
                                Err(error) => {
                                    return ProviderOperationCompletion::Failure(failure(
                                        ConversationOperationFailureKind::Unavailable,
                                        ConversationOperationFailureStage::Dispatch,
                                        ProviderOperationEffect::None,
                                        &format!(
                                            "failed to prepare per-session MCP authentication: {error}"
                                        ),
                                        operation_id,
                                        None,
                                    ));
                                }
                            },
                            None => (None, None),
                        };
                        let cwd = PathBuf::from(String::from(working_directory.clone()));
                        let work_roots = crate::provider_session_setup::session_work_roots(&configured_roots, &cwd, scratch_folder.as_deref(), &named_roots, auto);
                        let resume = crate::provider_operation_settlement::created_session_resume_inputs(requested_settings.mode.clone(), named_work_roots, scratch_folder.as_deref());
                        let Some(owner_door) = completion_backend.owner_door(&endpoint) else {
                            return ProviderOperationCompletion::Failure(unavailable_failure(operation_id, None));
                        };
                        let registration = registration.map(|registration| {
                            let (cwd, policy, creator, approver, resume) = (working_directory.clone(), requested_policy.clone(), created_by.clone(), approver.clone(), resume.clone());
                            registration.with_record(move |target, now| provider_session_record(target, cwd, policy, creator, approver, resume, now))
                        });
                        let result = owner_door.create_with_registration(
                            endpoint.clone(),
                            operation_id.clone(),
                            OpenSetup { cwd, scratch_folder, work_roots, mcp_session_auth },
                            RequestedProviderSettings {
                                mode: requested_settings.mode,
                                model: requested_settings.model,
                                effort: requested_settings.effort,
                                fast: match requested_settings.fast {
                                    None => FastRequest::OffIfOffered,
                                    Some(value) => FastRequest::Explicit(value),
                                },
                            },
                            configured_roots,
                            registration,
                        ).await;
                        if let Err(OwnerCreateFailure::RegistrationBeforeLaunch(ref reason)) = result {
                            return ProviderOperationCompletion::Failure(failure(
                                ConversationOperationFailureKind::Unavailable, ConversationOperationFailureStage::Dispatch,
                                ProviderOperationEffect::None, reason.clone().message(), operation_id, None,
                            ));
                        }
                        if let Err(OwnerCreateFailure::Registration(ref reason)) = result {
                            return ProviderOperationCompletion::Failure(failure(
                                ConversationOperationFailureKind::Unavailable, ConversationOperationFailureStage::Settlement,
                                ProviderOperationEffect::Applied, reason.clone().message(), operation_id, None,
                            ));
                        }
                        let completion = if let Err(OwnerCreateFailure::Activation {
                            reason,
                            session,
                            permission_mode,
                        }) = result {
                            tracing::debug!(?reason, "session harness refused create activation");
                            match SessionId::try_from(session.0) {
                                Ok(session_id) => {
                                    runtime.session_setup.record_created_mode(
                                        &String::from(session_id.clone()),
                                        &permission_mode,
                                    );
                                    let target = SessionRef { endpoint, session_id };
                                    ProviderOperationCompletion::FailureWithSession {
                                        failure: failure(
                                            ConversationOperationFailureKind::Unavailable,
                                            ConversationOperationFailureStage::Settlement,
                                            ProviderOperationEffect::Applied,
                                            "the provider created the session but could not activate it. Load or resume the recorded session",
                                            operation_id,
                                            Some(target.clone()),
                                        ),
                                        session_record: Box::new(provider_session_record(
                                            target,
                                            working_directory,
                                            requested_policy,
                                            created_by,
                                            approver,
                                            resume,
                                            completion_inner.now_ms(),
                                        )),
                                    }
                                }
                                Err(_) => ProviderOperationCompletion::Failure(failure(
                                    ConversationOperationFailureKind::ProtocolViolation,
                                    ConversationOperationFailureStage::Settlement,
                                    ProviderOperationEffect::Applied,
                                    "provider returned an invalid conversation identity",
                                    operation_id,
                                    None,
                                )),
                            }
                        } else {
                            let created = project_owner_create(result)
                                .and_then(|setup| setup.settings_failure.map_or(Ok(setup.created), Err));
                            match created {
                                Ok(created) => {
                                    match SessionId::try_from(created.provider_session_id) {
                                        Ok(session_id) => {
                                            let target = SessionRef {
                                                endpoint,
                                                session_id,
                                            };
                                            if let Some(catalog) = completion_backend.owner_session_catalog(&target).await {
                                                completion_inner.record_settings_catalog(target.clone(), catalog).await;
                                            }
                                            let mut observed = effective_settings(requested_policy.clone());
                                            observed.mode = created.effective_settings.mode;
                                            observed.model = created.effective_settings.model;
                                            observed.effort = created.effective_settings.effort;
                                            observed.fast = created.effective_settings.fast.map(crate::provider_operation_settlement::provider_fast_state);
                                            observed.requested_mode = created.permission_mode.requested;
                                            observed.mode_reason = created.permission_mode.reason.map(crate::provider_operation_settlement::provider_mode_reason);
                                            runtime.session_setup.record_requested_mode(&String::from(target.session_id.clone()), crate::provider_session_setup::RequestedModeRecord { requested_mode: observed.requested_mode.clone(), mode_reason: observed.mode_reason });
                                            ProviderOperationCompletion::Success {
                                                settlement: ConversationOperationSettlement::Created {
                                                    target: target.clone(),
                                                    effective_settings: observed,
                                                },
                                                target: Some(target.clone()),
                                                session_record: Some(Box::new(
                                                    provider_session_record(
                                                        target,
                                                        working_directory,
                                                        requested_policy,
                                                        created_by,
                                                        approver,
                                                        resume,
                                                        completion_inner.now_ms(),
                                                    ),
                                                )),
                                            }
                                        }
                                        Err(_) => ProviderOperationCompletion::Failure(failure(
                                            ConversationOperationFailureKind::ProtocolViolation,
                                            ConversationOperationFailureStage::Settlement,
                                            ProviderOperationEffect::Applied,
                                            "provider returned an invalid conversation identity",
                                            operation_id,
                                            None,
                                        )),
                                    }
                                }
                                Err(OperationFailureCause::CreatedWithoutSettings {
                                    provider_session_id,
                                    applied,
                                    failed,
                                    not_applied,
                                    permission_mode,
                                }) => {
                                    match SessionId::try_from(provider_session_id) {
                                    Ok(session_id) => {
                                        let target = SessionRef { endpoint, session_id };
                                        if let Some(catalog) = completion_backend.owner_session_catalog(&target).await {
                                            completion_inner.record_settings_catalog(target.clone(), catalog).await;
                                        }
                                        // Show keeps the requested mode and reason of a partial start too.
                                        runtime.session_setup.record_created_mode(&String::from(target.session_id.clone()), &permission_mode);
                                        ProviderOperationCompletion::Success {
                                            settlement: ConversationOperationSettlement::CreatedWithoutSettings {
                                                target: target.clone(),
                                                applied: applied.into_iter().map(provider_applied_setting).collect(),
                                                failed: vec![provider_failed_setting(failed)],
                                                not_applied: not_applied.into_iter().map(crate::provider_operation_settlement::provider_not_applied_setting).collect(),
                                            },
                                            target: Some(target.clone()),
                                            session_record: Some(Box::new(provider_session_record(
                                                target,
                                                working_directory,
                                                requested_policy,
                                                created_by,
                                                approver,
                                                resume,
                                                completion_inner.now_ms(),
                                            ))),
                                        }
                                    }
                                    Err(_) => ProviderOperationCompletion::Failure(failure(
                                        ConversationOperationFailureKind::ProtocolViolation,
                                        ConversationOperationFailureStage::Settlement,
                                        ProviderOperationEffect::Applied,
                                        "provider returned an invalid conversation identity after partial settings",
                                        operation_id,
                                        None,
                                    )),
                                    }
                                }
                                Err(OperationFailureCause::InvalidSetting {
                                    setting,
                                    value,
                                    advertised,
                                    provider_session_id,
                                    disposition,
                                }) => {
                                    let target = SessionId::try_from(provider_session_id)
                                        .ok()
                                        .map(|session_id| SessionRef { endpoint, session_id });
                                    let failure = invalid_setting_failure(
                                        operation_id,
                                        target.clone(),
                                        setting,
                                        value,
                                        advertised,
                                        disposition,
                                    );
                                    match (target, disposition) {
                                        (Some(target), InvalidSettingSessionDisposition::RemainsCreated) => {
                                            ProviderOperationCompletion::FailureWithSession {
                                                failure,
                                                session_record: Box::new(provider_session_record(
                                                    target,
                                                    working_directory,
                                                    requested_policy,
                                                    created_by,
                                                    approver,
                                                    resume,
                                                    completion_inner.now_ms(),
                                                )),
                                            }
                                        }
                                        _ => ProviderOperationCompletion::Failure(failure),
                                    }
                                }
                                Err(error) => ProviderOperationCompletion::Failure(runtime_failure(
                                    operation_id,
                                    None,
                                    error,
                                )),
                            }
                        };
                        let active_created_session = match &completion {
                            ProviderOperationCompletion::Success { target: Some(session), .. } => {
                                Some(session.clone())
                            }
                            ProviderOperationCompletion::Success {
                                session_record: Some(record),
                                ..
                            } => Some(record.target.clone()),
                            _ => None,
                        };
                        if let Some(session) = &active_created_session {
                            if let Some(guard) = mcp_token_guard {
                                let bound = guard.bind(session.clone());
                                tracing::debug!(bound, "bound per-session Hop 1 MCP token");
                            }
                            let outcome =
                                completion_inner.session_token_at_creation.request(session).await;
                            tracing::debug!(?outcome, "session token at creation");
                        } else {
                            // Activation failed or creation failed: explicitly drop the pending
                            // guard so its memory entry and any 0600 stdio token file are revoked
                            // immediately (a later load/resume mints a fresh bound token).
                            drop(mcp_token_guard);
                        }
                        if managed {
                            return match completion {
                                ProviderOperationCompletion::Success { settlement, target, .. } => ProviderOperationCompletion::Success { settlement, target, session_record: None },
                                ProviderOperationCompletion::FailureWithSession { failure, .. } => ProviderOperationCompletion::Failure(failure),
                                other => other,
                            };
                        }
                        completion
                    });
                    Ok(admitted_submission(snapshot))
                }
            }
        })
    }
}
