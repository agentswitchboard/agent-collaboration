//! Drain the session queue and settle writes in order.
use super::{
    Arc, CancellationToken, CancelledPromptIdentity, ConversationBindingIdentity, CustodyEnd,
    LaneEntry, LaneRequest, LaneTermination, MarkStatus, MarkedInput, OperationId,
    OwnerIncarnation, ProviderOperationEffect, ProviderOperationKind, ProviderOperationRecord,
    ProviderOperationStage, ProviderReconciliationState, QueuedAdmissionState, SessionStoreError,
    SessionStoreGuard, SessionStoreLaneTask, SessionStoreLaneWriter, SessionStoreSettlement,
    SessionStoreWrite, TaskTracker, UnknownRecovery,
};

impl SessionStoreLaneTask {
    #[cfg(any(test, feature = "test-support"))]
    pub async fn run(self, shutdown: CancellationToken) {
        self.run_tracked(shutdown, TaskTracker::new()).await;
    }

    pub async fn run_tracked(self, shutdown: CancellationToken, tasks: TaskTracker) {
        let _termination = self.termination;
        let writer = Arc::new(self.writer);
        let mut closing = false;
        loop {
            if !closing && shutdown.is_cancelled() {
                writer.lane.state().closed = true;
                closing = true;
            }
            if let Some(entry) = writer.take_entry() {
                // FIFO waits for the receipt. Stopping the runner cannot drop
                // a write after its transaction has submitted COMMIT.
                let writer = Arc::clone(&writer);
                if let Err(error) = tasks
                    .spawn(async move { writer.execute(entry).await })
                    .await
                {
                    tracing::error!(%error, "session store lane write task stopped");
                    return;
                }
            } else if closing {
                return;
            } else {
                tokio::select! {
                    () = shutdown.cancelled() => {}
                    () = writer.lane.inner.ready.notified() => {}
                }
            }
        }
    }
}

impl SessionStoreLaneWriter {
    async fn read_setup(&self) -> Result<SessionStoreSettlement, SessionStoreError> {
        use switchboard_session_store_contracts::SavedSessionCommand;

        let mut store = self.store.lock().await;
        if let Some((state, _)) = store.session_state_for_target(&self.target).await?
            && state.authorize(SavedSessionCommand::Load).is_err()
        {
            // Only an absent row can fall back to this attempt's explicit setup.
            return Ok(SessionStoreSettlement::SetupClosed);
        }
        let record = store.session_record(&self.target).await?;
        Ok(SessionStoreSettlement::Setup(record.map(Box::new)))
    }

    fn take_entry(&self) -> Option<LaneEntry> {
        self.lane.state().queue.pop_front()
    }

    async fn execute(&self, entry: LaneEntry) {
        let LaneEntry {
            owner,
            offered_at_ms,
            request,
            custody,
            dispatch,
            reply,
        } = entry;
        let operation = request.written_operation().cloned();
        #[cfg(any(test, feature = "test-support"))]
        let late_repair = matches!(
            &request,
            LaneRequest::Write(SessionStoreWrite::ReconcileLateCancelledPrompt { .. })
        );
        let result = match request {
            LaneRequest::Write(write) => self.write(owner, write, offered_at_ms).await,
            LaneRequest::FirstQueuedDispatch { marked, admission } => {
                let result = self
                    .store
                    .lock()
                    .await
                    .admit_queued_prompt_at_dispatch(*admission, &self.target, offered_at_ms)
                    .await;
                self.record_mark_result(owner, &marked, &result);
                if matches!(result, Err(SessionStoreError::TransitionConflict))
                    && let Some(queued) = self
                        .lane
                        .state()
                        .queued_admissions
                        .get_mut(&marked.operation)
                    && queued.owner == owner
                {
                    queued.state = QueuedAdmissionState::MarkRefused;
                }
                result.map(|row| SessionStoreSettlement::Operation(Box::new(row)))
            }
            LaneRequest::ReadSetup => self.read_setup().await,
            LaneRequest::Handover => {
                let mut state = self.lane.state();
                state.marks.retain(|_, mark| mark.owner != owner);
                state
                    .queued_admissions
                    .retain(|_, queued| queued.owner != owner);
                Ok(SessionStoreSettlement::HandedOver)
            }
            LaneRequest::SettleFailedOwnerMark(marked) => {
                let needs_cleanup =
                    self.lane
                        .state()
                        .marks
                        .get(&marked.operation)
                        .is_some_and(|mark| {
                            mark.owner == owner
                                && mark.input == marked.input
                                && mark.status != MarkStatus::DefinitivelyFailed
                        });
                if needs_cleanup {
                    self.write(
                        owner,
                        SessionStoreWrite::Terminal {
                            operation: marked.operation,
                            effect: ProviderOperationEffect::None,
                            reconciliation: ProviderReconciliationState::Confirmed,
                            stop_reason: None,
                            recovery: UnknownRecovery::Blocks,
                            cancelled_input: None,
                        },
                        offered_at_ms,
                    )
                    .await
                } else {
                    Ok(SessionStoreSettlement::MarkNeverWritten)
                }
            }
        };
        if result.is_err()
            && let (Some(binding), Some(operation), Some(_)) =
                (self.lane.inner.binding.get(), operation, &custody)
        {
            let mut store = self.store.lock().await;
            let observed = store.inspect(&operation).await;
            if observed.as_ref().is_err()
                || observed
                    .as_ref()
                    .ok()
                    .and_then(Option::as_ref)
                    .is_some_and(|row| row.target.as_ref() == Some(&self.target))
            {
                binding.preserve_residual(&operation, None, Some(self.target.clone()), observed);
            }
        }
        if let Some(dispatch) = dispatch {
            self.project_dispatch_receipt(dispatch, custody.as_ref(), &result)
                .await;
            #[cfg(any(test, feature = "test-support"))]
            if let Ok(SessionStoreSettlement::Operation(row)) = &result
                && row.stage == ProviderOperationStage::MayHaveDispatched
            {
                self.lane.notice_fixture_wait(
                    crate::binding_store_fixture::BindingFixtureWait::QueuedDispatchObserved(
                        row.operation_id.clone(),
                    ),
                );
            }
        }
        if let Some(custody) = custody {
            custody.settle(match &result {
                Ok(SessionStoreSettlement::MarkNeverWritten) => CustodyEnd::NoWrite,
                Ok(_) => CustodyEnd::Written,
                Err(_) => CustodyEnd::Failed,
            });
        }
        #[cfg(any(test, feature = "test-support"))]
        if late_repair && let Some(binding) = self.lane.inner.binding.get() {
            binding.fixture.waiting(
                &self.target,
                crate::binding_store_fixture::BindingFixtureWait::LatePromptRepair,
            );
        }
        let _caller_stopped_waiting = reply.send(result);
    }

    async fn write(
        &self,
        owner: OwnerIncarnation,
        request: SessionStoreWrite,
        offered_at_ms: i64,
    ) -> Result<SessionStoreSettlement, SessionStoreError> {
        if let SessionStoreWrite::Terminal { operation, .. } = &request {
            let mut state = self.lane.state();
            if state.has_no_queued_row(owner, operation) {
                state.queued_admissions.remove(operation);
                state.marks.remove(operation);
                return Ok(SessionStoreSettlement::MarkNeverWritten);
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(binding) = self.lane.inner.binding.get() {
            match &request {
                SessionStoreWrite::Terminal { operation, .. } => {
                    binding.fixture.hold_terminal_write(operation).await
                }
                SessionStoreWrite::SaveMode(value) => {
                    binding.fixture.hold_mode_write(&self.target, value).await
                }
                _ => {}
            }
        }
        let mut store = self.store.lock().await;
        match request {
            SessionStoreWrite::MarkDispatch(marked) => {
                let result = store
                    .mark_may_have_dispatched(&marked.operation, offered_at_ms)
                    .await;
                self.record_mark_result(owner, &marked, &result);
                result.map(|row| SessionStoreSettlement::Operation(Box::new(row)))
            }
            SessionStoreWrite::UndoDispatch(marked) => {
                let row = store
                    .unmark_undispatched(&marked.operation, offered_at_ms)
                    .await?;
                self.lane.state().marks.remove(&marked.operation);
                #[cfg(any(test, feature = "test-support"))]
                {
                    drop(store);
                    if let Some(binding) = self.lane.inner.binding.get() {
                        binding.fixture.hold_undo_receipt(&marked.operation).await;
                    }
                }
                Ok(SessionStoreSettlement::Operation(Box::new(row)))
            }
            SessionStoreWrite::ReconcileLateCancelledPrompt { operation, input } => {
                self.repair_cancelled_prompt(
                    store.as_mut(),
                    operation,
                    CancelledPromptIdentity {
                        owner,
                        input: *input,
                    },
                    offered_at_ms,
                )
                .await
            }
            SessionStoreWrite::Terminal {
                operation,
                effect,
                reconciliation,
                stop_reason,
                recovery,
                ..
            } => {
                let row = store
                    .record_terminal(
                        &operation,
                        effect,
                        reconciliation,
                        stop_reason,
                        offered_at_ms,
                    )
                    .await?;
                if let Some(binding) = self.lane.inner.binding.get() {
                    binding.refresh_durable_row(&row, Some(recovery));
                }
                let mut state = self.lane.state();
                state.marks.remove(&operation);
                state.queued_admissions.remove(&operation);
                Ok(SessionStoreSettlement::Operation(Box::new(row)))
            }
            SessionStoreWrite::ActivatedSession { operation, record } => {
                store.settle_session_operation(&operation, &record).await?;
                Ok(SessionStoreSettlement::Activated)
            }
            SessionStoreWrite::SaveSelection { model, effort } => {
                store
                    .record_session_selection(
                        &self.target,
                        model.as_deref(),
                        effort.as_deref(),
                        offered_at_ms,
                    )
                    .await?;
                Ok(SessionStoreSettlement::SelectionSaved)
            }
            SessionStoreWrite::SaveProviderResumeSessionId(id) => {
                store
                    .record_provider_resume_session_id(&self.target, &id, offered_at_ms)
                    .await?;
                Ok(SessionStoreSettlement::ProviderResumeIdSaved)
            }
            SessionStoreWrite::SaveMode(requested) => {
                store
                    .record_session_mode(&self.target, &requested, offered_at_ms)
                    .await?;
                Ok(SessionStoreSettlement::ModeSaved)
            }
        }
    }

    async fn repair_cancelled_prompt(
        &self,
        store: &mut dyn SessionStoreGuard,
        operation: OperationId,
        identity: CancelledPromptIdentity,
        offered_at_ms: i64,
    ) -> Result<SessionStoreSettlement, SessionStoreError> {
        // A queued repair is only evidence. Authority starts under the store
        // guard and requires the original still-retained lifecycle.
        let binding = self
            .lane
            .inner
            .binding
            .get()
            .ok_or(SessionStoreError::TransitionConflict)?;
        let authority = binding
            .late_prompt_repair
            .get()
            .and_then(|authorize| authorize(&self.target, &operation, &identity))
            .ok_or(SessionStoreError::TransitionConflict)?;
        let row = store
            .inspect(&operation)
            .await?
            .ok_or(SessionStoreError::NotFound)?;
        if row.target.as_ref() != Some(&self.target)
            || row.operation_kind != ProviderOperationKind::ConversationPrompt
            || row.stage != ProviderOperationStage::Terminal
            || row.effect != ProviderOperationEffect::Unknown
            || !matches!(
                row.reconciliation_state,
                ProviderReconciliationState::Unresolved
                    | ProviderReconciliationState::NotReconcilable
            )
            || !matches!(&row.binding, ConversationBindingIdentity::ExternalProvider { binding }
                if binding.endpoint == self.target.endpoint && binding.generation == authority.generation)
        {
            return Err(SessionStoreError::TransitionConflict);
        }
        let row = store
            .confirm_recorded_target(&operation, offered_at_ms)
            .await?;
        binding.refresh_durable_row(&row, None);
        Ok(SessionStoreSettlement::Operation(Box::new(row)))
    }

    fn record_mark_result(
        &self,
        owner: OwnerIncarnation,
        marked: &MarkedInput,
        result: &Result<ProviderOperationRecord, SessionStoreError>,
    ) {
        if matches!(
            result,
            Err(SessionStoreError::NotFound | SessionStoreError::TransitionConflict)
        ) && let Some(mark) = self.lane.state().marks.get_mut(&marked.operation)
            && mark.owner == owner
            && mark.input == marked.input
        {
            mark.status = MarkStatus::DefinitivelyFailed;
        }
    }
}

impl Drop for LaneTermination {
    fn drop(&mut self) {
        let queued = {
            let mut state = self.0.state();
            state.closed = true;
            std::mem::take(&mut state.queue)
        };
        // These entries never reached the writer. Release their exact tickets
        // outside the queue lock and let each reply channel close.
        for entry in queued {
            if let Some(custody) = entry.custody {
                custody.settle(CustodyEnd::Released);
            }
        }
    }
}
