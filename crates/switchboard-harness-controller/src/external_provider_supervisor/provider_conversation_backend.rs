use super::{
    ConversationBindingIdentity, ConversationCancelRequest, ConversationCloseRequest,
    ConversationLoadRequest, ConversationOperationFailureKind, ConversationOperationFailureStage,
    ConversationOperationReconcileRequest, ConversationOperationShowRequest,
    ConversationOperationSnapshot, ConversationOperationSubmission,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest,
    ConversationOperationWaitResult, ConversationOutputUnavailableReason,
    ConversationPromptRequest, ConversationResumeRequest, Duration, EndpointRef,
    ExternalProviderSupervisor, OperationId, PreparedOperation, ProviderBindingIdentity,
    ProviderConversationFuture, ProviderOperationEffect, ProviderOperationKind,
    ProviderOperationStage, ProviderPromptContentsRequest, ProviderSessionInspectFuture,
    ProviderSessionInspectRequest, ProviderSettingsAcceptRequest, ProviderSettingsFuture,
    ProviderSettingsSetRequest, admitted_submission, existing_submission, failure,
    provider_session_inspection, provider_session_lifecycle, provider_session_record,
    provider_settings_control, snapshot_failure, snapshot_from_record, unavailable_failure,
};
use provider_session_machines::session_lifecycle_machine::RestoreVia;

impl ExternalProviderSupervisor {
    pub fn resume(
        &self,
        request: ConversationResumeRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        provider_session_lifecycle::resume(self, request)
    }

    pub fn close(
        &self,
        request: ConversationCloseRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        self.close_legacy(request)
    }

    pub fn inspect_session(
        &self,
        request: ProviderSessionInspectRequest,
    ) -> ProviderSessionInspectFuture<'_> {
        Box::pin(provider_session_inspection::inspect(self, request))
    }

    pub fn settings_set(&self, request: ProviderSettingsSetRequest) -> ProviderSettingsFuture<'_> {
        self.settings_set_with_transport(
            request,
            collaboration_contracts::SettingsTransportAuthority::ModelTcp,
        )
    }

    pub fn settings_set_with_transport(
        &self,
        request: ProviderSettingsSetRequest,
        transport: collaboration_contracts::SettingsTransportAuthority,
    ) -> ProviderSettingsFuture<'_> {
        Box::pin(provider_settings_control::set(self, request, transport))
    }

    pub fn settings_accept(
        &self,
        request: ProviderSettingsAcceptRequest,
    ) -> ProviderSettingsFuture<'_> {
        self.settings_accept_with_transport(
            request,
            collaboration_contracts::SettingsTransportAuthority::ModelTcp,
        )
    }

    pub fn settings_accept_with_transport(
        &self,
        request: ProviderSettingsAcceptRequest,
        transport: collaboration_contracts::SettingsTransportAuthority,
    ) -> ProviderSettingsFuture<'_> {
        Box::pin(provider_settings_control::accept(self, request, transport))
    }

    pub fn binding(&self, endpoint: &EndpointRef) -> Option<ProviderBindingIdentity> {
        self.inner
            .endpoints
            .get(endpoint)
            .map(|binding| binding.identity.clone())
    }

    pub fn lookup_existing(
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

    pub fn load(
        &self,
        request: ConversationLoadRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        let operation_id = request.operation_id.clone();
        let failure_target = Some(request.target.clone());
        let deadline = self.admission_deadline();
        let backend = self.clone();
        self.retain_operation(operation_id, failure_target, async move {
            let target = request.target.clone();
            if let Some(existing) = backend
                .replay_before_dispatch(
                    deadline,
                    &request.operation_id,
                    ProviderOperationKind::ConversationLoad,
                    &target,
                )
                .await?
            {
                return Ok(existing);
            }
            let before = backend.live_owner(&target);
            backend
                .inner
                .store
                .wait_for_account(&target)
                .await
                .map_err(|_| {
                    super::unavailable_failure(request.operation_id.clone(), Some(target.clone()))
                })?;
            let turn = match backend.free_session_load_turn(&target, before) {
                Ok(turn) => turn,
                Err(running) => {
                    return backend
                        .join_load(running, request.operation_id, target, RestoreVia::Load)
                        .await;
                }
            };
            let (lease, claude_load) = backend.fence_load(&target, &request.operation_id).await?;
            let deadline = backend.admission_deadline();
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
                    *live
                        .lease
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = lease;
                    let operation_id = request.operation_id.clone();
                    let record = Box::new(provider_session_record(
                        backend.inner.pin(&target),
                        target,
                        request.working_directory,
                        request.requested_policy,
                        request.requested_by,
                        request.approver,
                        switchboard_session_store_contracts::ProviderSessionResumeInputs::default(),
                        backend.inner.now_ms(),
                    ));
                    let completion_backend = backend.clone();
                    backend.spawn_operation_for_handoff(operation_id.clone(), live, async move {
                        let ended = super::provider_owner_operations::restore(
                            &completion_backend,
                            operation_id,
                            record,
                            RestoreVia::Load,
                            claude_load,
                        )
                        .await;
                        turn.end(super::session_load_turns::end_of(&ended));
                        ended
                    });
                    Ok(admitted_submission(snapshot))
                }
            }
        })
    }

    pub fn prompt(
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

    pub fn cancel(
        &self,
        request: ConversationCancelRequest,
    ) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
        let operation_id = request.operation_id.clone();
        let failure_target = Some(request.target.clone());
        let deadline = self.admission_deadline();
        let backend = self.clone();
        self.retain_operation(operation_id, failure_target, async move {
            let target = request.target.clone();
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
            let before_load = backend
                .within_admission(
                    deadline,
                    &request.operation_id,
                    Some(&target),
                    backend.prompt_before_load(&request),
                )
                .await?;
            if let Some(prompt) = before_load {
                return backend.cancel_prompt_before_load(request, prompt).await;
            }
            backend
                .hydrate_dispatch_pin(&target, &request.operation_id)
                .await?;
            let (binding, _runtime) = backend.runtime_binding(
                &target.endpoint,
                &request.operation_id,
                Some(target.clone()),
            )?;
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

    pub fn show(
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
                    // Read before the owner's queue: a prompt that is handed over meanwhile is
                    // in one of the two.
                    let before_owner = match &snapshot.target {
                        Some(target) => {
                            self.inner
                                .prompts_before_load
                                .before_owner(target, &request.operation_id)
                                .await
                        }
                        None => None,
                    };
                    let owner_queue = snapshot
                        .target
                        .as_ref()
                        .and_then(|target| self.owner_session_snapshot(target))
                        .and_then(|owner| {
                            let recording = owner.recording_wait_of(operation?);
                            let mut line = owner.queue.into_iter();
                            line.find(|entry| {
                                !entry.started && Some(entry.input.operation) == operation
                            })
                            .map(|entry| (entry.input, recording))
                        });
                    if let Some(prompt) = before_owner {
                        snapshot.queue_state =
                            Some(collaboration_protocol::ConversationOperationQueueState::QUEUED);
                        snapshot.input_id = Some(prompt.input_id.clone());
                    } else if let Some((input, recording)) = owner_queue {
                        snapshot.queue_state =
                            Some(super::recording_wait_notice::queued(recording));
                        snapshot.input_id = Some(input.input);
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

    pub fn wait(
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
                let mut waits_since = None;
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
                    let still_waiting = tokio::select! {
                        changed = router_clock::timeout_at(clock, deadline, changed) => {
                            changed.is_err()
                        }
                        () = self.recording_wait_worth_telling(
                            &operation_id,
                            &live,
                            &mut waits_since,
                        ) => true,
                    };
                    if still_waiting {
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

    pub fn reconcile(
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
            #[cfg(any(test, feature = "test-support"))]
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
            #[cfg(any(test, feature = "test-support"))]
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
            let target = record.target.clone();
            let record = store
                .reconcile_unowned_operation(record, self.inner.now_ms())
                .await
                .map_err(|_| unavailable_failure(request.operation_id.clone(), target))?;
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
