use std::sync::Arc;

use codex_router_secret_store::{
    data_key_custody::{DataKeyCreation, DataKeyCustody, PooledCredentialDataKey},
    enrollment_row_sealer::{EnrollmentRowCredential, EnrollmentRowSealer},
    model::SecretStoreError,
};
use router_clock::RuntimeClock;
use state_machine_core::StateMachine;
use switchboard_credentials_store::{
    CredentialsStore, CredentialsStoreError, EnrollmentRowCorruption, EnrollmentRowStoreError,
    EnrollmentRowWrite, StoredEnrollmentRow,
};
use switchboard_machine_enrollment::{
    BindingGeneration, ConditionalWrite, CredentialStoreError, EnrollmentBinding,
    EnrollmentContext, EnrollmentEnd, EnrollmentKey, EnrollmentMetadata, KeyedEnrollment,
    MachineId, RefreshCredential, SecretValue, StoredEnrollment,
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};

use crate::{
    EnrollmentMutation, EnrollmentRequest, EnrollmentWorkerExit, MutationStage, WriteResult,
    enrollment_row_machine::{PreparedReplacement, end_locked, replace_locked},
    enrollment_row_mapping::{EnrollmentSnapshot, enrollment_metadata, seal_context},
    enrollment_worker_machine::{
        EnrollmentWorkerMachine, WorkerAdmission, WorkerEvent, WorkerState,
    },
};

pub(crate) struct EnrollmentWorker<Custody: DataKeyCustody> {
    store: CredentialsStore,
    custody: Arc<Custody>,
    machine_id: MachineId,
    clock: Arc<dyn RuntimeClock + Send + Sync>,
    pending_key: Option<JoinHandle<Result<PooledCredentialDataKey, SecretStoreError>>>,
    #[cfg(test)]
    test_dependencies: Option<TestDependencies>,
}

/// Why a replacement row was not built. The write is then refused under the row's lock.
enum NotPrepared {
    /// The saved row, its key or its generation does not allow this replacement.
    Refused,
    /// The new login could not be sealed.
    NotEncoded,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ReadFailure {
    #[error(transparent)]
    Corrupt(#[from] EnrollmentRowCorruption),
    #[error("enrollment row storage is unavailable")]
    StorageUnavailable,
    #[error("enrollment row key is unavailable")]
    KeyUnavailable,
    #[error("enrollment row credential could not be opened")]
    SealedBytesUnreadable,
}

impl From<ReadFailure> for CredentialStoreError {
    fn from(failure: ReadFailure) -> Self {
        match failure {
            // The row was read, but no usable login comes out of it.
            ReadFailure::Corrupt(_) | ReadFailure::SealedBytesUnreadable => Self::Decode,
            ReadFailure::StorageUnavailable | ReadFailure::KeyUnavailable => Self::Read,
        }
    }
}

impl From<EnrollmentRowStoreError> for ReadFailure {
    fn from(error: EnrollmentRowStoreError) -> Self {
        match error {
            EnrollmentRowStoreError::Corrupt(reason) => Self::Corrupt(reason),
            _ => Self::StorageUnavailable,
        }
    }
}

impl<Custody: DataKeyCustody> EnrollmentWorker<Custody> {
    pub(crate) fn new(
        store: CredentialsStore,
        custody: Arc<Custody>,
        machine_id: MachineId,
        clock: Arc<dyn RuntimeClock + Send + Sync>,
    ) -> Self {
        Self {
            store,
            custody,
            machine_id,
            clock,
            pending_key: None,
            #[cfg(test)]
            test_dependencies: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn inject_test_faults(&mut self, faults: Arc<TestWriteFaults>) {
        self.test_dependencies = Some(TestDependencies { faults });
    }

    pub(crate) async fn run(
        &mut self,
        mut requests: mpsc::UnboundedReceiver<EnrollmentRequest>,
        mut shutdown: watch::Receiver<WorkerAdmission>,
        enrollment_changes: watch::Sender<u64>,
    ) -> EnrollmentWorkerExit {
        while shutdown.borrow_and_update().allows_request() {
            let request = tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                request = requests.recv() => request,
            };
            let Some(request) = request else {
                break;
            };
            if EnrollmentWorkerMachine::transition(
                &WorkerState::Running(*shutdown.borrow()),
                WorkerEvent::BeginRequest,
            )
            .is_err()
            {
                break;
            }
            self.handle(request, &enrollment_changes).await;
        }
        shutdown.borrow().loop_exit()
    }

    pub(crate) async fn close_resources(mut self) -> Result<(), CredentialsStoreError> {
        #[cfg(test)]
        if let Some(test) = &self.test_dependencies {
            test.faults.at_resource_cleanup().await;
        }
        // After a worker task ends unexpectedly, its blocking Keychain call may
        // still own resources. It cannot be cancelled by dropping its waiter.
        if let Some(pending_key) = self.pending_key.take() {
            #[cfg(test)]
            let pending_key =
                test_faults::observe_pending_key_reap(pending_key, self.test_dependencies.as_ref());
            let _ = pending_key.await;
        }
        let result = self.store.close().await;
        #[cfg(test)]
        if let Some(test) = &self.test_dependencies {
            return test.faults.connection_close_result(result);
        }
        result
    }

    async fn handle(
        &mut self,
        request: EnrollmentRequest,
        enrollment_changes: &watch::Sender<u64>,
    ) {
        match request {
            EnrollmentRequest::Read { key, reply } if !reply.is_closed() => {
                let _ = reply.send(self.read(key.as_ref()).await);
            }
            EnrollmentRequest::ReadMetadata(reply) if !reply.is_closed() => {
                let _ = reply.send(self.read_metadata().await);
            }
            EnrollmentRequest::Mutate {
                expected,
                mutation,
                reply,
                stage,
            } if !reply.is_closed() => {
                let result = self.mutate(expected, mutation, &stage).await;
                if matches!(
                    result,
                    Ok(ConditionalWrite::Applied) | Err(CredentialStoreError::OutcomeNotKnown)
                ) {
                    enrollment_changes.send_modify(|revision| *revision = revision.wrapping_add(1));
                }
                let _ = reply.send(result);
            }
            _ => {}
        }
    }

    async fn read_metadata(&mut self) -> Result<EnrollmentMetadata, ReadFailure> {
        let row = self
            .store
            .read_enrollment_metadata(&self.machine_id)
            .await?;
        Ok(enrollment_metadata(row, &self.machine_id)?)
    }

    async fn read(
        &mut self,
        requested: Option<&EnrollmentKey>,
    ) -> Result<KeyedEnrollment, ReadFailure> {
        let snapshot = self.snapshot().await?;
        if let Some(requested) = requested
            && snapshot.key().is_some_and(|key| key != requested)
        {
            return Ok(KeyedEnrollment::DifferentEnrollment);
        }
        let stored = match snapshot {
            EnrollmentSnapshot::Empty => StoredEnrollment::Empty,
            EnrollmentSnapshot::Ended {
                generation,
                why,
                key,
                deployment,
            } => StoredEnrollment::Ended {
                generation,
                why,
                key,
                deployment,
            },
            EnrollmentSnapshot::Active {
                key,
                deployment,
                generation,
                owner_person_id,
                sealed,
            } => {
                let row_context = seal_context(&key, &deployment, generation)
                    .map_err(|_| ReadFailure::Corrupt(EnrollmentRowCorruption::Deployment))?;
                let sealer = self
                    .acquire_key(true)
                    .await
                    .map_err(|_| ReadFailure::KeyUnavailable)?;
                let credential = sealer
                    .open(&row_context, &sealed)
                    .map_err(|_| ReadFailure::SealedBytesUnreadable)?;
                let refresh_token = SecretValue::copy_from_utf8(credential.expose_bytes())
                    .ok_or(ReadFailure::SealedBytesUnreadable)?;
                StoredEnrollment::Active(EnrollmentBinding {
                    generation,
                    context: EnrollmentContext {
                        machine_id: key.machine_id,
                        organization_id: key.organization_id,
                        deployment,
                    },
                    credential: RefreshCredential {
                        enrollment_id: key.enrollment_id,
                        refresh_token,
                    },
                    owner_person_id,
                })
            }
        };
        Ok(KeyedEnrollment::Snapshot(stored))
    }

    async fn mutate(
        &mut self,
        expected: BindingGeneration,
        mutation: EnrollmentMutation,
        stage: &MutationStage,
    ) -> WriteResult {
        let (decision, definite_error) = match mutation {
            EnrollmentMutation::Replace(binding) => {
                let prepared = self.prepare_replacement(expected, &binding).await;
                let definite_error = match &prepared {
                    Err(NotPrepared::NotEncoded) => CredentialStoreError::Encode,
                    Ok(_) | Err(NotPrepared::Refused) => CredentialStoreError::Replace,
                };
                #[cfg(test)]
                if prepared.is_ok()
                    && let Some(test) = &self.test_dependencies
                {
                    test.faults.at_prepared_replacement().await;
                }
                (
                    MutationDecision::Replace {
                        context: binding.context,
                        prepared: prepared.ok(),
                    },
                    definite_error,
                )
            }
            EnrollmentMutation::End(why) => {
                (MutationDecision::End(why), CredentialStoreError::Remove)
            }
        };

        let expected_sql = i64::try_from(expected.get()).map_err(|_| definite_error)?;
        let timestamp = self.clock.now().unix_millis();
        let machine_id = &self.machine_id;
        let write = async {
            // The caller can distinguish reply loss before the first poll of
            // this transaction from loss during a possible durable write.
            stage.begin_transaction();
            match decision {
                MutationDecision::Replace { context, prepared } => {
                    self.store
                        .write_enrollment_row(machine_id, expected_sql, timestamp, |row| {
                            replace_locked(
                                EnrollmentSnapshot::from_row(row, machine_id),
                                expected,
                                &context,
                                prepared,
                            )
                        })
                        .await
                }
                MutationDecision::End(why) => {
                    self.store
                        .write_enrollment_ending(machine_id, expected_sql, timestamp, |row| {
                            end_locked(enrollment_metadata(row, machine_id), expected, why)
                        })
                        .await
                }
            }
        };
        #[cfg(not(test))]
        let outcome = write.await;
        #[cfg(test)]
        let outcome = if let Some(test) = &self.test_dependencies {
            test.faults.apply(write).await
        } else {
            write.await
        };
        self.finish_mutation(expected, outcome, definite_error)
            .await
    }

    async fn finish_mutation(
        &mut self,
        expected: BindingGeneration,
        outcome: Result<EnrollmentRowWrite<CredentialStoreError>, EnrollmentRowStoreError>,
        definite_error: CredentialStoreError,
    ) -> WriteResult {
        match outcome {
            Ok(EnrollmentRowWrite::Applied) => Ok(ConditionalWrite::Applied),
            Ok(EnrollmentRowWrite::Superseded) => Ok(ConditionalWrite::Superseded),
            // The row's rules refuse a replacement that was not prepared, whatever the reason.
            Ok(EnrollmentRowWrite::Aborted(CredentialStoreError::Replace)) => Err(definite_error),
            Ok(EnrollmentRowWrite::Aborted(error)) => Err(error),
            Err(EnrollmentRowStoreError::Commit(_)) => {
                #[cfg(test)]
                if let Some(test) = &self.test_dependencies {
                    test.faults
                        .probes
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                let observed = if definite_error == CredentialStoreError::Remove {
                    self.store
                        .probe_enrollment_ending(&self.machine_id)
                        .await
                        .ok()
                        .and_then(|row| enrollment_metadata(row, &self.machine_id).ok())
                        .map(|metadata| match metadata {
                            EnrollmentMetadata::Empty => BindingGeneration::EMPTY,
                            EnrollmentMetadata::Active { generation, .. }
                            | EnrollmentMetadata::Ended { generation, .. } => generation,
                        })
                } else {
                    self.store
                        .probe_enrollment_commit(&self.machine_id)
                        .await
                        .ok()
                        .and_then(|row| EnrollmentSnapshot::from_row(row, &self.machine_id).ok())
                        .map(|snapshot| snapshot.generation())
                };
                if observed == Some(expected) {
                    Err(definite_error)
                } else {
                    Err(CredentialStoreError::OutcomeNotKnown)
                }
            }
            Err(_) => Err(definite_error),
        }
    }

    async fn prepare_replacement(
        &mut self,
        expected: BindingGeneration,
        binding: &EnrollmentBinding,
    ) -> Result<Box<PreparedReplacement>, NotPrepared> {
        let current = self.snapshot().await.map_err(|_| NotPrepared::Refused)?;
        if current.generation() != expected
            || expected.binding_successor() != Some(binding.generation)
            || self.machine_id != binding.context.machine_id
            || !current.matches_scope(&binding.context)
        {
            return Err(NotPrepared::Refused);
        }
        #[cfg(test)]
        if let Some(test) = &self.test_dependencies {
            test.faults.at_replacement_witness().await;
        }
        let sealed_bytes_present = matches!(current, EnrollmentSnapshot::Active { .. });
        let sealer = match self.acquire_key(true).await {
            Ok(sealer) => sealer,
            Err(SecretStoreError::KeyMissing) if !sealed_bytes_present => {
                let fresh = self.snapshot().await.map_err(|_| NotPrepared::Refused)?;
                if fresh.generation() != expected
                    || matches!(fresh, EnrollmentSnapshot::Active { .. })
                {
                    return Err(NotPrepared::Refused);
                }
                self.acquire_key(false)
                    .await
                    .map_err(|_| NotPrepared::Refused)?
            }
            Err(_) => return Err(NotPrepared::Refused),
        };
        if let EnrollmentSnapshot::Active {
            key,
            deployment,
            generation,
            sealed,
            ..
        } = &current
        {
            let predecessor =
                seal_context(key, deployment, *generation).map_err(|_| NotPrepared::Refused)?;
            sealer
                .open(&predecessor, sealed)
                .map_err(|_| NotPrepared::Refused)?;
        }
        let context = seal_context(
            &binding.key(),
            &binding.context.deployment,
            binding.generation,
        )
        .map_err(|_| NotPrepared::NotEncoded)?;
        let credential =
            EnrollmentRowCredential::copy_from(binding.credential.refresh_token.expose_secret())
                .ok_or(NotPrepared::NotEncoded)?;
        let sealed = sealer
            .seal(&context, &credential)
            .map_err(|_| NotPrepared::NotEncoded)?;
        let row = StoredEnrollmentRow::Active {
            generation: i64::try_from(binding.generation.get())
                .map_err(|_| NotPrepared::NotEncoded)?,
            organization_id: binding.context.organization_id.to_string(),
            deployment: binding.context.deployment.origin().as_str().to_owned(),
            enrollment_id: binding.credential.enrollment_id.to_string(),
            owner_person_id: binding.owner_person_id.clone(),
            sealed,
        };
        Ok(Box::new(PreparedReplacement {
            witness: current,
            row,
        }))
    }

    async fn snapshot(&mut self) -> Result<EnrollmentSnapshot, ReadFailure> {
        let row = self.store.read_enrollment_row(&self.machine_id).await?;
        Ok(EnrollmentSnapshot::from_row(row, &self.machine_id)?)
    }

    /// A row holding sealed bytes needs its existing key; only an unsealed row
    /// may provision one. The load runs as its own task so a cancelled request
    /// still leaves its custody work for `close_resources` to reap.
    async fn acquire_key(
        &mut self,
        sealed_bytes_present: bool,
    ) -> Result<EnrollmentRowSealer, SecretStoreError> {
        let creation = if sealed_bytes_present {
            DataKeyCreation::MustExist
        } else {
            DataKeyCreation::MayCreate
        };
        let custody = Arc::clone(&self.custody);
        let task = tokio::spawn(async move { custody.load(creation).await });
        let result = self.pending_key.insert(task).await;
        self.pending_key = None;
        result
            .map_err(|_| SecretStoreError::KeyUnavailable)?
            .map(EnrollmentRowSealer::from_key)
    }
}

enum MutationDecision {
    Replace {
        context: EnrollmentContext,
        prepared: Option<Box<PreparedReplacement>>,
    },
    End(EnrollmentEnd),
}

#[cfg(test)]
#[path = "enrollment_worker_test_faults.rs"]
mod test_faults;

#[cfg(test)]
pub(crate) use test_faults::{TestDependencies, TestWriteFault, TestWriteFaults};
