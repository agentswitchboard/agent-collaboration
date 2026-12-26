//! Provider conversation creation: admitted start intake, Hop 1 MCP token
//! mint/bind/revoke, and operation settlement projection.

use std::{path::PathBuf, sync::Arc};

use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationFailureKind, ConversationOperationFailureStage,
    ConversationOperationSettlement, ConversationOperationSubmission, ProviderOperationEffect,
    ProviderOperationKind, SessionId, SessionRef,
};
use provider_session_machines::{
    InvalidSettingSessionDisposition,
    harness_lifecycle::{FastRequest, OpenSetup, RequestedProviderSettings},
};

use super::{
    ExternalProviderSupervisor, OperationFailureCause, PreparedOperation,
    ProviderConversationFuture, ProviderOperationCompletion, admitted_submission,
    effective_settings, existing_submission, failure, invalid_setting_failure,
    provider_applied_setting, provider_create_result::project_owner_create,
    provider_failed_setting, provider_session_record, runtime_failure,
};
use crate::session_owner_door::OwnerCreateFailure;

impl ExternalProviderSupervisor {
    pub(super) fn create_provider(
        &self,
        request: ConversationCreateRequest,
        registration: Option<Box<dyn super::controller_ports::PreparedStart>>,
    ) -> ProviderConversationFuture<'static, ConversationOperationSubmission> {
        let operation_id = request.operation_id.clone();
        let backend = self.clone();
        self.retain_operation(operation_id, None, async move {
            let entry = backend.endpoint_identity(&request.endpoint, &request.operation_id)?;
            let binding = entry.identity.clone();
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
                && collaboration_contracts::is_full_access_mode(
                    binding.runtime.provider,
                    mode,
                )
            {
                // Full access only with the Mac owner's approval, used once at
                // Central before anything launches (D119, P1).
                backend.inner.authority.use_create_approval(
                    &request,
                    registration.as_ref().map(|start| start.workspace_id()),
                    mode,
                ).await?;
            }
            let model = request.settings.as_ref().and_then(|settings| settings.model.clone());
            let (runtime, reserved, seat, account_profile_id) = if let Some(pool) = entry.pool() {
                let selection = pool.select(
                    backend.inner.door_builder(entry),
                    model.as_deref(),
                    &request.operation_id,
                ).await?;
                match selection {
                    super::account_doors::CreateSeat::Reserved { reservation, start } => {
                        (start.await?, Some(reservation), None, None)
                    }
                    super::account_doors::CreateSeat::Selected { profile, start } => {
                        let (door, ticket) = start.await?;
                        (door, None, Some(ticket), Some(profile))
                    }
                }
            } else {
                let door = entry.single().cloned().ok_or_else(|| {
                    super::unavailable_failure(request.operation_id.clone(), None)
                })?;
                (door, None, None, None)
            };
            let deadline = backend.admission_deadline();
            let sign_ins = runtime.begin_login_use();
            let reservation = reserved.as_ref().map(Arc::downgrade);
            let place_created = match (&reservation, &seat) {
                (Some(held), _) => {
                    let held = held.clone();
                    Some(Arc::new(move |session: &str| {
                        held.upgrade()
                            .is_some_and(|held| held.record_pin(session.to_owned()))
                            .then_some(())
                            .ok_or_else(|| "Antigravity account pin collision".to_owned())
                    }) as crate::session_authority::PlaceCreatedSession)
                }
                (None, Some(seat)) => Some(seat.place_created()),
                (None, None) => None,
            };
            let account = reserved.as_ref().map(|held| held.id());
            // A create on one account never holds up the owner's other accounts.
            let mode = super::provider_admission_policy::AdmissionMode {
                account: account_profile_id.as_ref().map(|profile| profile.as_uuid()),
                ..super::provider_admission_policy::AdmissionMode::HANDOFF
            };
            // Registration and every outcome of this create must agree at the first insert.
            let created_record = move |target, cwd, policy, creator, approver, resume, now| {
                let mut record = provider_session_record(account, target, cwd, policy, creator, approver, resume, now);
                record.account_profile_id = account_profile_id;
                record
            };
            let prepared = backend
                .admit_scoped(
                    deadline,
                    request.operation_id.clone(),
                    ProviderOperationKind::ConversationCreate,
                    binding.clone(),
                    None,
                    mode,
                    reserved,
                )
                .await?;
            match prepared {
                PreparedOperation::Existing(operation) => {
                    if let Some(start) = registration.as_ref() {
                        start.check_reuse(request.operation_id)?;
                    }
                    Ok(existing_submission(operation))
                }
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
                    let pin_operation = operation_id.clone();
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
                        let (mcp_session_auth, mcp_token_custody) =
                            match completion_inner.mcp_tokens.as_ref().map(|tokens| tokens.mint_for_create(endpoint.clone(), operation_id.clone())).transpose() {
                                Ok(Some((auth, pending))) => (Some(auth), Some(pending)),
                                Ok(None) => (None, None),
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
                            };
                        let cwd = PathBuf::from(String::from(working_directory.clone()));
                        let work_roots = crate::provider_session_setup::session_work_roots(&configured_roots, &cwd, &named_roots, auto);
                        let resume = crate::provider_operation_settlement::created_session_resume_inputs(requested_settings.mode.clone(), named_work_roots, scratch_folder.as_deref());
                        let owner_door = runtime.owners.clone();
                        let mut setup = OpenSetup { cwd, scratch_folder, work_roots, workspace_plugin_paths: Vec::new(), mcp_session_auth };
                        let workspace = registration.as_ref().map(|start| start.workspace_id());
                        if owner_door.prepare_workspace_plugins(&mut setup, workspace).await.is_err() {
                            return ProviderOperationCompletion::Failure(failure(
                                ConversationOperationFailureKind::Unavailable,
                                ConversationOperationFailureStage::Dispatch,
                                ProviderOperationEffect::None,
                                "could not load workspace plugins",
                                operation_id,
                                None,
                            ));
                        }
                        let registration = registration.map(|registration| {
                            let (cwd, policy, creator, approver, resume) = (working_directory.clone(), requested_policy.clone(), created_by.clone(), approver.clone(), resume.clone());
                            registration.with_record(Box::new(move |target, now| created_record(target, cwd, policy, creator, approver, resume, now)))
                        });
                        let result = owner_door.create_with_registration(
                            endpoint.clone(),
                            operation_id.clone(),
                            setup,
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
                            mcp_token_custody,
                            place_created,
                        ).await;
                        if let Err(OwnerCreateFailure::RegistrationBeforeLaunch(ref reason)) = result {
                            return ProviderOperationCompletion::Failure(failure(
                                ConversationOperationFailureKind::Unavailable, ConversationOperationFailureStage::Dispatch,
                                ProviderOperationEffect::None, reason.message, operation_id, None,
                            ));
                        }
                        if let Err(OwnerCreateFailure::Registration(ref reason)) = result {
                            return ProviderOperationCompletion::Failure(failure(
                                reason.kind, ConversationOperationFailureStage::Settlement,
                                ProviderOperationEffect::Applied, &reason.diagnostic, operation_id, None,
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
                                        session_record: Box::new(created_record(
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
                                            if let Some(profile) = &runtime.profile {
                                                profile.record_family(String::from(target.session_id.clone()), model.as_deref());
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
                                                    created_record(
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
                                        if let Some(profile) = &runtime.profile {
                                            profile.record_family(String::from(target.session_id.clone()), model.as_deref());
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
                                            session_record: Some(Box::new(created_record(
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
                                                session_record: Box::new(created_record(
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
                        let mut completion = completion;
                        if let ProviderOperationCompletion::Failure(ref mut failure) | ProviderOperationCompletion::FailureWithSession{ref mut failure,..}=completion {
                            runtime.explain_login_refusal(sign_ins, failure).await;
                        }
                        let completion = match seat {
                            Some(create) => create.settle_created_session(pin_operation, managed, completion).await,
                            None => completion,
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
                            #[cfg(any(test, feature = "test-support"))]
                            pause_before_catalog_lookup(&completion_inner).await;
                            // Managed Claude resolves the owner only after placement. A worker
                            // that retired in the meantime cannot supply a catalogue.
                            if let Some(catalog) = completion_backend.owner_session_catalog(session).await {
                                completion_inner.record_settings_catalog(session.clone(), catalog).await;
                            }
                            let outcome =
                                completion_inner.session_token_at_creation.request(session).await;
                            tracing::debug!(?outcome, "session token at creation");
                        }
                        if matches!(&completion, ProviderOperationCompletion::Success { .. } | ProviderOperationCompletion::FailureWithSession { .. })
                            && let Some(held) = reservation.and_then(|weak| weak.upgrade())
                        {
                            held.commit_to_live_session();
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

#[cfg(any(test, feature = "test-support"))]
#[expect(
    clippy::unwrap_used,
    reason = "A broken test fixture must fail the calling test"
)]
pub async fn pause_before_catalog_lookup(inner: &super::SupervisorInner) {
    let pause = inner.catalog_lookup_pause.lock().unwrap().take();
    if let Some(pause) = pause {
        let _ = pause.entered.send(());
        let _ = pause.release.await;
    }
}

#[cfg(any(test, feature = "test-support"))]
impl ExternalProviderSupervisor {
    pub fn create_unregistered_for_test(
        &self,
        request: ConversationCreateRequest,
    ) -> ProviderConversationFuture<'static, ConversationOperationSubmission> {
        self.create_provider(request, None)
    }
}
