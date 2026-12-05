use super::provider_create_result::project_owner_create;
use crate::session_owner_door::OwnerCreateFailure;
use provider_session_machines::{
    InvalidSettingSessionDisposition,
    harness_lifecycle::{FastRequest, OpenSetup, RequestedProviderSettings},
};
use std::path::PathBuf;
use switchboard_session_registration::{AdmittedProviderStart, PreparedRegistration};

use super::{
    Arc, ConversationBindingIdentity, ConversationCancelRequest, ConversationCloseRequest,
    ConversationCreateRequest, ConversationLoadRequest, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationReconcileRequest,
    ConversationOperationSettlement, ConversationOperationShowRequest,
    ConversationOperationSnapshot, ConversationOperationSubmission,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest,
    ConversationOperationWaitResult, ConversationOutputUnavailableReason,
    ConversationPromptRequest, ConversationResumeRequest, Duration, EndpointRef,
    ExternalProviderSupervisor, OperationFailureCause, OperationId, PreparedOperation,
    ProviderBindingIdentity, ProviderConversationBackend, ProviderConversationFuture,
    ProviderOperationCompletion, ProviderOperationEffect, ProviderOperationKind,
    ProviderOperationStage, ProviderPromptContentsRequest, ProviderReconciliationState,
    ProviderSessionInspectFuture, ProviderSessionInspectRequest, ProviderSettingsAcceptRequest,
    ProviderSettingsFuture, ProviderSettingsSetRequest, SessionId, SessionRef, admitted_submission,
    effective_settings, existing_submission, failure, invalid_setting_failure,
    provider_applied_setting, provider_failed_setting, provider_session_inspection,
    provider_session_lifecycle, provider_session_record, provider_settings_control,
    runtime_failure, snapshot_failure, snapshot_from_record, unavailable_failure,
};

impl ProviderConversationBackend for ExternalProviderSupervisor {
    fn resume(
        &self,
        request: ConversationResumeRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        provider_session_lifecycle::resume(self, request)
    }

    fn close(
        &self,
        request: ConversationCloseRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        provider_session_lifecycle::close(self, request)
    }

    fn inspect_session(
        &self,
        request: ProviderSessionInspectRequest,
    ) -> ProviderSessionInspectFuture<'_> {
        Box::pin(provider_session_inspection::inspect(self, request))
    }

    fn settings_set(&self, request: ProviderSettingsSetRequest) -> ProviderSettingsFuture<'_> {
        self.settings_set_with_transport(
            request,
            collaboration_contracts::SettingsTransportAuthority::ModelTcp,
        )
    }

    fn settings_set_with_transport(
        &self,
        request: ProviderSettingsSetRequest,
        transport: collaboration_contracts::SettingsTransportAuthority,
    ) -> ProviderSettingsFuture<'_> {
        Box::pin(provider_settings_control::set(self, request, transport))
    }

    fn settings_accept(
        &self,
        request: ProviderSettingsAcceptRequest,
    ) -> ProviderSettingsFuture<'_> {
        self.settings_accept_with_transport(
            request,
            collaboration_contracts::SettingsTransportAuthority::ModelTcp,
        )
    }

    fn settings_accept_with_transport(
        &self,
        request: ProviderSettingsAcceptRequest,
        transport: collaboration_contracts::SettingsTransportAuthority,
    ) -> ProviderSettingsFuture<'_> {
        Box::pin(provider_settings_control::accept(self, request, transport))
    }

    fn binding(&self, endpoint: &EndpointRef) -> Option<ProviderBindingIdentity> {
        self.inner
            .bindings
            .get(endpoint)
            .map(|binding| binding.identity.clone())
    }

    fn lookup_existing(
        &self,
        operation_id: OperationId,
    ) -> ProviderConversationFuture<'_, Option<ConversationOperationSnapshot>> {
        Box::pin(async move {
            self.inner
                .store
                .lock()
                .await
                .inspect(&operation_id)
                .await
                .map_err(|_| unavailable_failure(operation_id.clone(), None))?
                .map(snapshot_from_record)
                .transpose()
                .map_err(|message| snapshot_failure(operation_id, message))
        })
    }

    fn create(
        &self,
        request: ConversationCreateRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        if let Some(central) = self.inner.central_start_admission.get() {
            use switchboard_message_system::{CentralWorkNextMove, CentralWorkRefusalStatus};

            let (kind, message) = match central.registered_link() {
                Err(refusal) if refusal.valid_move() == CentralWorkNextMove::EnrollThisMac => (
                    ConversationOperationFailureKind::Unavailable,
                    "enroll this Mac before starting a session",
                ),
                Err(refusal) if refusal.status == CentralWorkRefusalStatus::EnrollmentEnded => (
                    ConversationOperationFailureKind::Unavailable,
                    "this Mac's enrollment ended; enroll again before starting a session",
                ),
                Err(_) => (
                    ConversationOperationFailureKind::Unavailable,
                    "Central's enrolled link is not ready; try again when it is connected",
                ),
                Ok(_) => (
                    ConversationOperationFailureKind::AuthenticationRequired,
                    "this start has no Central authorization for the exact caller and request",
                ),
            };
            return Box::pin(async move {
                Err(failure(
                    kind,
                    ConversationOperationFailureStage::Validation,
                    ProviderOperationEffect::None,
                    message,
                    request.operation_id,
                    None,
                ))
            });
        }
        self.create_provider(request, None)
    }

    fn load(
        &self,
        request: ConversationLoadRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        let operation_id = request.operation_id.clone();
        let failure_target = Some(request.target.clone());
        let deadline = self.admission_deadline();
        let backend = self.clone();
        self.retain_operation(operation_id, failure_target, async move {
            let target = request.target.clone();
            backend
                .require_registered_target(deadline, &request.operation_id, &target)
                .await?;
            let (binding, runtime) = backend.runtime_binding(
                &target.endpoint,
                &request.operation_id,
                Some(target.clone()),
            )?;
            if !runtime.connection.capabilities(None).await.load {
                return Err(failure(
                    ConversationOperationFailureKind::UnsupportedCapability,
                    ConversationOperationFailureStage::Binding,
                    ProviderOperationEffect::None,
                    "provider runtime does not support conversation load",
                    request.operation_id,
                    Some(target),
                ));
            }
            let prepared = backend
                .prepare_operation(
                    deadline,
                    request.operation_id.clone(),
                    ProviderOperationKind::ConversationLoad,
                    binding,
                    Some(&target),
                )
                .await?;
            match prepared {
                PreparedOperation::Existing(operation) => Ok(existing_submission(operation)),
                PreparedOperation::Admitted { snapshot, live } => {
                    let operation_id = request.operation_id.clone();
                    let record = Box::new(provider_session_record(
                        target,
                        request.working_directory,
                        request.requested_policy,
                        request.requested_by,
                        request.approver,
                        switchboard_session_store::ProviderSessionResumeInputs::default(),
                        backend.inner.now_ms(),
                    ));
                    let completion_backend = backend.clone();
                    backend.spawn_operation_for_handoff(operation_id.clone(), live, async move {
                        super::provider_owner_operations::restore(
                            &completion_backend,
                            operation_id,
                            record,
                            provider_session_machines::session_lifecycle_machine::RestoreVia::Load,
                        )
                        .await
                    });
                    Ok(admitted_submission(snapshot))
                }
            }
        })
    }

    fn prompt(
        &self,
        request: ConversationPromptRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        let operation_id = request.operation_id.clone();
        let target = Some(request.target.clone());
        match ProviderPromptContentsRequest::from_prompt_request(request) {
            Ok(contents_request) => self.prompt_contents(contents_request),
            Err(error) => self.retain_operation(operation_id, target, async move { Err(*error) }),
        }
    }

    fn cancel(
        &self,
        request: ConversationCancelRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        let operation_id = request.operation_id.clone();
        let failure_target = Some(request.target.clone());
        let deadline = self.admission_deadline();
        let backend = self.clone();
        self.retain_operation(operation_id, failure_target, async move {
            let target = request.target.clone();
            let (binding, _runtime) = backend.runtime_binding(
                &target.endpoint,
                &request.operation_id,
                Some(target.clone()),
            )?;
            let existing = backend
                .within_admission(deadline, &request.operation_id, Some(&target), async {
                    backend
                        .inner
                        .store
                        .lock()
                        .await
                        .inspect(&request.operation_id)
                        .await
                })
                .await?
                .map_err(|_| {
                    unavailable_failure(request.operation_id.clone(), Some(target.clone()))
                })?;
            if let Some(record) = existing {
                // A reused ID must name the same kind and session (D1 R15).
                if !super::provider_operation_admission::same_request(
                    &record,
                    ProviderOperationKind::ConversationCancel,
                    Some(&target),
                ) {
                    return Err(super::provider_operation_admission::reused_id_failure(
                        request.operation_id,
                        Some(target),
                    ));
                }
                let snapshot = snapshot_from_record(record)
                    .map_err(|message| snapshot_failure(request.operation_id, message))?;
                return Ok(existing_submission(snapshot));
            }
            let target_operation = backend
                .within_admission(
                    deadline,
                    &request.operation_id,
                    Some(&target),
                    backend.inspect_record(&request.target_operation_id),
                )
                .await??;
            let active_started_steer = backend
                .owner_session_snapshot(&target)
                .and_then(|snapshot| snapshot.provider_started_turn)
                .is_some_and(|active| {
                    active.operation.to_string() == request.target_operation_id.as_str()
                });
            if target_operation.operation_kind != ProviderOperationKind::ConversationPrompt
                || target_operation.target.as_ref() != Some(&target)
                || !matches!(
                    &target_operation.binding,
                    ConversationBindingIdentity::ExternalProvider { binding }
                        if request.generation.as_ref() == Some(&binding.generation)
                )
                || (target_operation.stage == ProviderOperationStage::Terminal
                    && !active_started_steer)
            {
                return Err(failure(
                    ConversationOperationFailureKind::NotFound,
                    ConversationOperationFailureStage::Validation,
                    ProviderOperationEffect::None,
                    "target provider prompt operation is not active on this binding",
                    request.operation_id,
                    Some(target),
                ));
            }
            let prepared = backend
                .admit_operation(
                    deadline,
                    request.operation_id.clone(),
                    ProviderOperationKind::ConversationCancel,
                    binding,
                    Some(&target),
                    super::provider_admission_policy::AdmissionMode::canceling(
                        &request.target_operation_id,
                    ),
                )
                .await?;
            match prepared {
                PreparedOperation::Existing(operation) => Ok(existing_submission(operation)),
                PreparedOperation::Admitted { snapshot, live } => {
                    let operation_id = request.operation_id.clone();
                    let target_operation_id = request.target_operation_id;
                    let completion_backend = backend.clone();
                    backend.spawn_operation_for_handoff(operation_id.clone(), live, async move {
                        super::provider_owner_operations::cancel(
                            &completion_backend,
                            operation_id,
                            target,
                            target_operation_id,
                        )
                        .await
                    });
                    Ok(admitted_submission(snapshot))
                }
            }
        })
    }

    fn show(
        &self,
        request: ConversationOperationShowRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSnapshot> {
        Box::pin(async move {
            let stored_record = self
                .inner
                .store
                .lock()
                .await
                .inspect(&request.operation_id)
                .await
                .map_err(|_| unavailable_failure(request.operation_id.clone(), None))?;
            if let Some(record) = stored_record {
                let mut snapshot = snapshot_from_record(record)
                    .map_err(|message| snapshot_failure(request.operation_id.clone(), message))?;
                if snapshot.stage == ProviderOperationStage::Admitted {
                    let operation = uuid::Uuid::parse_str(request.operation_id.as_str()).ok();
                    let owner_queue = snapshot
                        .target
                        .as_ref()
                        .and_then(|target| self.owner_session_snapshot(target))
                        .and_then(|owner| {
                            owner.queue.into_iter().find(|entry| {
                                !entry.started && Some(entry.input.operation) == operation
                            })
                        });
                    if let Some(queued) = owner_queue {
                        snapshot.queue_state = Some(
                            collaboration_protocol::ConversationOperationQueueState::RouterQueued,
                        );
                        snapshot.input_id = Some(queued.input.input);
                    } else if let Some(queued) = self
                        .inner
                        .queued_operations
                        .snapshot(&request.operation_id)
                        .map_err(|message| {
                            snapshot_failure(request.operation_id.clone(), message)
                        })?
                    {
                        snapshot.queue_state = queued.queue_state;
                        snapshot.input_id = queued.input_id;
                    }
                }
                return Ok(snapshot);
            }
            if let Some(snapshot) = self
                .inner
                .queued_operations
                .snapshot(&request.operation_id)
                .map_err(|message| snapshot_failure(request.operation_id.clone(), message))?
            {
                return Ok(snapshot);
            }
            Err(failure(
                ConversationOperationFailureKind::NotFound,
                ConversationOperationFailureStage::Settlement,
                ProviderOperationEffect::None,
                "the Router has no record of this operation ID",
                request.operation_id,
                None,
            ))
        })
    }

    fn wait(
        &self,
        request: ConversationOperationWaitRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationWaitResult> {
        Box::pin(async move {
            let timeout_seconds = u32::from(request.timeout_seconds);
            let operation_id = request.operation_id;
            let live = self
                .inner
                .live_operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .operations
                .get(&operation_id)
                .cloned();
            if let Some(live) = live {
                let clock = self.inner.clock.as_ref();
                let deadline = clock
                    .monotonic_now()
                    .after(Duration::from_secs(timeout_seconds.into()));
                loop {
                    let changed = live.changed.notified();
                    if let Some(result) = live.result.lock().await.clone() {
                        let settlement = result?;
                        let operation =
                            snapshot_from_record(self.inspect_record(&operation_id).await?)
                                .map_err(|message| {
                                    snapshot_failure(operation_id.clone(), message)
                                })?;
                        return Ok(ConversationOperationWaitResult {
                            operation,
                            output: ConversationOperationWaitOutput::Available { settlement },
                        });
                    }
                    if router_clock::timeout_at(clock, deadline, changed)
                        .await
                        .is_err()
                    {
                        // Through show, so a queued prompt says so (D1 R12).
                        let operation = self
                            .show(ConversationOperationShowRequest {
                                operation_id: operation_id.clone(),
                            })
                            .await?;
                        return Ok(ConversationOperationWaitResult {
                            operation,
                            output: ConversationOperationWaitOutput::Pending,
                        });
                    }
                }
            }

            let record = self.inspect_record(&operation_id).await?;
            let output = if record.stage == ProviderOperationStage::Terminal {
                ConversationOperationWaitOutput::OutputUnavailable {
                    reason: if record.admitted_at_ms <= self.inner.started_at_ms {
                        ConversationOutputUnavailableReason::HostRestarted
                    } else {
                        ConversationOutputUnavailableReason::NotRetained
                    },
                }
            } else {
                ConversationOperationWaitOutput::Pending
            };
            let operation = snapshot_from_record(record)
                .map_err(|message| snapshot_failure(operation_id, message))?;
            Ok(ConversationOperationWaitResult { operation, output })
        })
    }

    fn reconcile(
        &self,
        request: ConversationOperationReconcileRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSnapshot> {
        let deadline = self.admission_deadline();
        Box::pin(async move {
            // Let an existing reservation use the store before taking it here.
            router_clock::timeout_at(
                self.inner.clock.as_ref(),
                deadline,
                self.wait_for_reservation(&request.operation_id),
            )
            .await
            .map_err(|_| {
                super::operation_store_deadline_failed(
                    request.operation_id.clone(),
                    None,
                    ConversationOperationFailureStage::Reconciliation,
                    ProviderOperationEffect::None,
                )
            })?;
            // Every admission is indexed before it can insert its durable row.
            // Holding the store across the sample and write excludes a commit
            // by a reservation that arrives after the sample.
            #[cfg(test)]
            self.pause_reconcile_for_test(
                super::supervisor_test_pauses::ReconcilePausePoint::BeforeStore,
            )
            .await;
            let mut store = self.inner.store.lock().await;
            let is_live = self
                .inner
                .live_operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .holds_custody_of(&request.operation_id);
            #[cfg(test)]
            self.pause_reconcile_for_test(
                super::supervisor_test_pauses::ReconcilePausePoint::HoldingStore,
            )
            .await;
            let record = store
                .inspect(&request.operation_id)
                .await
                .map_err(|_| unavailable_failure(request.operation_id.clone(), None))?
                .ok_or_else(|| {
                    failure(
                        ConversationOperationFailureKind::NotFound,
                        ConversationOperationFailureStage::Settlement,
                        ProviderOperationEffect::None,
                        "the Router has no record of this operation ID",
                        request.operation_id.clone(),
                        None,
                    )
                })?;
            if is_live {
                return snapshot_from_record(record)
                    .map_err(|message| snapshot_failure(request.operation_id, message));
            }
            let record = if record.reconciliation_state == ProviderReconciliationState::Unresolved {
                store
                    .record_not_reconcilable(&request.operation_id, self.inner.now_ms())
                    .await
                    .map_err(|_| unavailable_failure(request.operation_id.clone(), record.target))?
            } else {
                record
            };
            self.inner.refresh_durable_operation(&record);
            drop(store);
            snapshot_from_record(record).map_err(|message| {
                failure(
                    ConversationOperationFailureKind::ProtocolViolation,
                    ConversationOperationFailureStage::Reconciliation,
                    ProviderOperationEffect::Unknown,
                    message,
                    request.operation_id,
                    None,
                )
            })
        })
    }
}

impl ExternalProviderSupervisor {
    /// Internal admission yields the exact immutable create request. The
    /// public conversation DTO cannot supply this capability.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Approvals A5 owns the future public proof intake."
        )
    )]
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
                            OpenSetup { cwd, scratch_folder, work_roots },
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
                        if managed {
                            return match completion {
                                ProviderOperationCompletion::Success { settlement, target, .. } => ProviderOperationCompletion::Success { settlement, target, session_record: None },
                                ProviderOperationCompletion::FailureWithSession { failure, .. } => ProviderOperationCompletion::Failure(failure),
                                other => other,
                            };
                        }
                        let session = match &completion {
                            ProviderOperationCompletion::Success { session_record: Some(record), .. }
                            | ProviderOperationCompletion::FailureWithSession { session_record: record, .. } => Some(&record.target),
                            _ => None,
                        };
                        if let Some(session) = session {
                            let outcome = completion_inner.session_token_at_creation.request(session).await;
                            tracing::debug!(?outcome, "session token at creation");
                        }
                        completion
                    });
                    Ok(admitted_submission(snapshot))
                }
            }
        })
    }
}

#[cfg(test)]
#[path = "provider_conversation_backend_test.rs"]
mod tests;

#[cfg(test)]
#[path = "managed_start_test.rs"]
mod managed_start_tests;

#[cfg(test)]
#[path = "managed_start_permission_fixture.rs"]
mod permission_fixture;

#[cfg(test)]
#[path = "managed_workspace_test.rs"]
mod managed_workspace_tests;

#[cfg(test)]
#[path = "managed_secret_test.rs"]
mod managed_secret_tests;

#[cfg(test)]
#[path = "session_token_at_creation_test.rs"]
mod session_token_tests;
