use super::{
    ConversationBindingIdentity, ConversationCancelRequest, ConversationCloseRequest,
    ConversationCreateRequest, ConversationLoadRequest, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationReconcileRequest,
    ConversationOperationShowRequest, ConversationOperationSnapshot,
    ConversationOperationSubmission, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, ConversationOperationWaitResult,
    ConversationOutputUnavailableReason, ConversationPromptRequest, ConversationResumeRequest,
    Duration, EndpointRef, ExternalProviderSupervisor, OperationId, PreparedOperation,
    ProviderBindingIdentity, ProviderConversationBackend, ProviderConversationFuture,
    ProviderOperationEffect, ProviderOperationKind, ProviderOperationStage,
    ProviderPromptContentsRequest, ProviderReconciliationState, ProviderSessionInspectFuture,
    ProviderSessionInspectRequest, ProviderSettingsAcceptRequest, ProviderSettingsFuture,
    ProviderSettingsSetRequest, admitted_submission, existing_submission, failure,
    provider_session_inspection, provider_session_lifecycle, provider_session_record,
    provider_settings_control, snapshot_failure, snapshot_from_record, unavailable_failure,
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

    fn create_from_authenticated_session(
        &self,
        request: ConversationCreateRequest,
        creator: collaboration_contracts::AuthenticatedSessionCreator,
        workspace: Option<collaboration_protocol::WorkspaceId>,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        ExternalProviderSupervisor::create_from_authenticated_session(
            self, request, creator, workspace,
        )
    }

    fn create_remote_from_authenticated_session(
        &self,
        request: ConversationCreateRequest,
        creator: collaboration_contracts::AuthenticatedSessionCreator,
        workspace: Option<collaboration_protocol::WorkspaceId>,
        timeout: Duration,
    ) -> ProviderConversationFuture<'_, collaboration_protocol::ConversationCreateOutcome> {
        ExternalProviderSupervisor::create_remote_from_authenticated_session(
            self, request, creator, workspace, timeout,
        )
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

#[cfg(test)]
#[path = "authenticated_create_intake_fixture.rs"]
mod authenticated_create_intake_fixture;

#[cfg(test)]
#[path = "authenticated_create_intake_test.rs"]
mod authenticated_create_intake_tests;
