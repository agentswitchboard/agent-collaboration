use super::{
    AdmissionWrite, Arc, ConversationOperationFailure, CustodyEnd, ExternalProviderSupervisor,
    LiveOperation, OperationId, PreparedOperation, ProviderOperationAdmissionResult,
    ProviderOperationEffect, ProviderOperationRecord, ProviderReconciliationState, SessionRef,
    admission_expired, admission_failure, oneshot, snapshot_failure, snapshot_from_record,
};
impl ExternalProviderSupervisor {
    pub(super) async fn complete_admission(
        &self,
        write: AdmissionWrite,
        reply: oneshot::Sender<Result<PreparedOperation, ConversationOperationFailure>>,
        accepted: oneshot::Receiver<()>,
    ) {
        let AdmissionWrite {
            operation,
            target,
            antigravity_account_id,
            deadline,
            live,
        } = write;
        let operation_id = operation.operation_id.clone();
        live.host_write_begun();
        let kind = operation.operation_kind;
        let target = target.as_ref();
        let clock = self.inner.clock.as_ref();
        let acquire_store = async {
            // Tests can hold the reservation before any admission SQL runs.
            #[cfg(any(test, feature = "test-support"))]
            {
                let pause = self
                    .inner
                    .admission_test_pause
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                if let Some(pause) = pause {
                    let _result = pause.entered.send(());
                    let _result = pause.release.await;
                }
            }
            self.inner.store.lock().await
        };
        let Ok(mut store) = self
            .within_admission(deadline, &operation_id, target, acquire_store)
            .await
        else {
            self.drop_reservation(&operation_id, &live, false);
            let _result = reply.send(Err(admission_expired(&operation_id, target)));
            return;
        };
        let eligible = || clock.monotonic_now() < deadline && !reply.is_closed();
        match store
            .admit_with_target(
                operation,
                target,
                None,
                antigravity_account_id,
                Box::new(eligible),
            )
            .await
        {
            Ok(Some(ProviderOperationAdmissionResult::Admitted(record))) => {
                // Keep the same store guard until a late admission is terminal.
                // Nobody can hand it to an owner after the caller gets known unsent.
                if eligible() {
                    let result = snapshot_from_record(record)
                        .map(|snapshot| PreparedOperation::Admitted {
                            snapshot,
                            live: Arc::clone(&live),
                        })
                        .map_err(|message| snapshot_failure(operation_id.clone(), message));
                    if result.is_ok() {
                        // A queued reply can race the caller's deadline. Custody
                        // transfers only if the caller consumed the admission.
                        if reply.send(result).is_ok() && accepted.await.is_ok() {
                            live.admitted();
                            return;
                        }
                    } else {
                        let _result = reply.send(result);
                    }
                }
                let end = match store
                    .record_terminal(
                        &operation_id,
                        ProviderOperationEffect::None,
                        ProviderReconciliationState::Confirmed,
                        None,
                        self.inner.now_ms(),
                    )
                    .await
                {
                    Ok(row) => {
                        self.inner.refresh_durable_operation(&row);
                        CustodyEnd::Written
                    }
                    Err(error) => {
                        tracing::error!(operation = operation_id.as_str(), %error, "could not settle unsent provider admission");
                        CustodyEnd::Failed
                    }
                };
                self.drop_reservation_after(&operation_id, &live, false, end);
            }
            Ok(Some(ProviderOperationAdmissionResult::Existing(record))) => {
                self.drop_reservation(&operation_id, &live, true);
                let _result =
                    reply.send(Self::existing_operation(operation_id, record, kind, target));
            }
            Ok(None) => {
                self.drop_reservation(&operation_id, &live, false);
                let _result = reply.send(Err(admission_expired(&operation_id, target)));
            }
            Err(error) => {
                self.drop_reservation_after(&operation_id, &live, false, CustodyEnd::Failed);
                tracing::warn!(operation = operation_id.as_str(), %error, "could not persist provider admission");
                let _result = reply.send(Err(admission_failure(
                    operation_id,
                    "provider operation admission could not be persisted",
                    target.cloned(),
                )));
            }
        }
    }

    /// The operation's durable row, read in one statement.
    #[expect(
        clippy::result_large_err,
        reason = "The typed failure retains the full published operation payload."
    )]
    pub(crate) async fn stored_operation(
        &self,
        operation_id: &OperationId,
        failure_target: &Option<SessionRef>,
    ) -> Result<Option<ProviderOperationRecord>, ConversationOperationFailure> {
        self.inner
            .store
            .lock()
            .await
            .inspect(operation_id)
            .await
            .map_err(|_| {
                admission_failure(
                    operation_id.clone(),
                    "provider operation admission could not be inspected",
                    failure_target.clone(),
                )
            })
    }

    /// Waits while another request's reservation of this ID awaits its
    /// durable insert.
    pub(in crate::external_provider_supervisor) async fn wait_for_reservation(
        &self,
        operation_id: &OperationId,
    ) {
        loop {
            let reserved = self
                .inner
                .live_operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .operations
                .get(operation_id)
                .filter(|operation| operation.is_reserving())
                .cloned();
            let Some(reserved) = reserved else {
                return;
            };
            let changed = reserved.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if !reserved.is_reserving() {
                return;
            }
            changed.await;
        }
    }

    /// Ends a reservation that cannot be handed to a dispatch caller.
    pub(in crate::external_provider_supervisor) fn drop_reservation(
        &self,
        operation_id: &OperationId,
        live: &Arc<LiveOperation>,
        conflict: bool,
    ) {
        self.drop_reservation_after(operation_id, live, conflict, CustodyEnd::Dropped);
    }

    fn drop_reservation_after(
        &self,
        operation_id: &OperationId,
        live: &Arc<LiveOperation>,
        conflict: bool,
        end: CustodyEnd,
    ) {
        let mut operations = self
            .inner
            .live_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if operations
            .operations
            .get(operation_id)
            .is_some_and(|held| Arc::ptr_eq(held, live))
        {
            operations.operations.remove(operation_id);
        }
        drop(operations);
        live.dropped(conflict, end);
        self.inner.wake_operation_eligibility(live);
    }
}
