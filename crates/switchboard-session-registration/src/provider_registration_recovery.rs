//! Recovery of the rows present at Host startup and later Central settlements.

use std::{future::Future, time::Duration};

use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{
    EndSessionTarget, PresentedSessionSecret, RouterEndCause, SessionCreator,
};
use switchboard_message_system::{
    MessageSystemObservation, MessageSystemStatus, RegisteredWorkLink, WorkLinkEnrollment,
};
use switchboard_session_store_contracts::{
    ProviderRegistrationCreator, ProviderRegistrationState, ProviderSessionEnding,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use workspace_ids::CentralSessionId;

use super::{
    ProviderSessionRegistration, RegistrationFailure, attachment_uses_enrollment,
    attachment_uses_link,
    registration_state::{
        OpenBindingFailure, RegisterFailure, RegistrationAttempt, RegistrationEndDuty,
        SaveDisposition, StartupDuty, StartupRegistration, StartupSnapshotState, save_disposition,
    },
    replacement_for,
};

async fn wait_recovery_retry(
    clock: &dyn router_clock::RuntimeClock,
    retry_at: Option<router_clock::ClockInstant>,
) {
    match retry_at {
        Some(at) => clock.sleep_until(at).await,
        None => std::future::pending().await,
    }
}

async fn retry_snapshot(clock: &dyn router_clock::RuntimeClock) {
    clock.sleep_for(Duration::from_secs(30)).await;
}

impl ProviderSessionRegistration {
    /// An error reports the first scan to the Host. The tracked watcher still retries it.
    pub async fn start_reconciliation<Close>(
        &self,
        status: watch::Receiver<MessageSystemObservation>,
        stopped: CancellationToken,
        tasks: &tokio_util::task::TaskTracker,
        warn_retry_failure: fn(RegistrationFailure),
        close_local: impl Fn(SessionRef) -> Close + Send + Sync + 'static,
    ) -> Result<(), RegistrationFailure>
    where
        Close: Future<Output = ()> + Send,
    {
        let retire = std::sync::Arc::new(close_local);
        let close = retire.clone();
        self.start_reconciliation_with_closes(
            status,
            stopped,
            tasks,
            warn_retry_failure,
            move |target| retire(target),
            move |target| close(target),
            |_| std::future::ready(()),
        )
        .await
    }

    /// Permanent settlement retires bearer custody. Reversible close stops only the live run.
    #[expect(
        clippy::too_many_arguments,
        reason = "The registration watcher has distinct terminal, reversible close and reopen callbacks."
    )]
    pub async fn start_reconciliation_with_closes<Retire, Close, Reopen>(
        &self,
        status: watch::Receiver<MessageSystemObservation>,
        stopped: CancellationToken,
        tasks: &tokio_util::task::TaskTracker,
        warn_retry_failure: fn(RegistrationFailure),
        close_local: impl Fn(SessionRef) -> Retire + Send + Sync + 'static,
        close_reversible: impl Fn(SessionRef) -> Close + Send + Sync + 'static,
        reopen: impl Fn(SessionRef) -> Reopen + Send + Sync + 'static,
    ) -> Result<(), RegistrationFailure>
    where
        Retire: Future<Output = ()> + Send,
        Close: Future<Output = ()> + Send,
        Reopen: Future<Output = ()> + Send,
    {
        let forward_stop = stopped.child_token();
        let close_local = std::sync::Arc::new(close_local);
        let retire = close_local.clone();
        let close_local = move |target| close_local(target);
        // The install itself wakes readers. Capture any link change they could miss.
        let link_watcher = self.calls.subscribe_registered_link();
        let scope_notifier = self.install_read_scope().await;
        #[cfg(any(test, feature = "test-support"))]
        self.after_scope_install.reached().await;
        self.forward_link_changes(link_watcher, scope_notifier, forward_stop.clone(), tasks);
        let side_stop = forward_stop.child_token();
        let forward_guard = forward_stop.drop_guard();
        let (snapshot, initial_scan) = match self.load_startup_snapshot().await {
            Ok(rows) => (StartupSnapshotState::Loaded(rows), Ok(())),
            Err(error) => (StartupSnapshotState::Pending, Err(error)),
        };
        let registrar = self.clone();
        tasks.spawn(async move {
            let _forward_guard = forward_guard;
            tokio::select! {
                () = stopped.cancelled() => {},
                () = registrar.watch_registrations(
                    snapshot, status, stopped.clone(), warn_retry_failure, (close_local, close_reversible, reopen),
                ) => {},
            }
        });
        self.start_side_recovery(side_stop, tasks, move |target| retire(target))
            .await;
        initial_scan
    }

    async fn load_startup_snapshot(&self) -> Result<Vec<StartupRegistration>, RegistrationFailure> {
        let mut store = self.store.lock().await;
        let mut rows = store
            .unsettled_provider_registrations()
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        let registered: Vec<_> = rows
            .iter()
            .filter(|(_, state)| matches!(state, ProviderRegistrationState::Registered { .. }))
            .map(|(target, _)| target.clone())
            .collect();
        if let Err(error) = store.recover_side_cleanup(&registered, self.now_ms()).await {
            tracing::warn!(%error,"side cleanup unavailable during registration recovery");
        }
        self.read_custody.install(&mut rows);
        self.local_records.seed_from_rows(&rows);
        drop(store);
        for (target, state) in &rows {
            if let ProviderRegistrationState::Registered {
                attachment,
                binding,
            } = state
            {
                self.ensure_session_header(target, attachment, &binding.central_session_id)
                    .await;
            }
        }
        Ok(rows
            .into_iter()
            .filter_map(StartupRegistration::from_row)
            .collect())
    }

    async fn watch_registrations<
        Retire: Future<Output = ()>,
        Close: Future<Output = ()>,
        Reopen: Future<Output = ()>,
    >(
        &self,
        mut snapshot: StartupSnapshotState,
        mut status: watch::Receiver<MessageSystemObservation>,
        stopped: CancellationToken,
        warn_retry_failure: fn(RegistrationFailure),
        callbacks: (
            impl Fn(SessionRef) -> Retire,
            impl Fn(SessionRef) -> Close,
            impl Fn(SessionRef) -> Reopen,
        ),
    ) {
        let (close_local, close_reversible, reopen) = callbacks;
        let mut registered_changes = self.calls.subscribe_registered_link();
        let mut pushes = self.calls.session_control_changes();
        let mut last_link: Option<RegisteredWorkLink> = None;
        while matches!(snapshot, StartupSnapshotState::Pending) {
            tokio::select! {
                () = stopped.cancelled() => return,
                changed = status.changed() => if changed.is_err() { return },
                () = retry_snapshot(self.clock.as_ref()) => {}
            }
            match self.load_startup_snapshot().await {
                Ok(rows) => snapshot = StartupSnapshotState::Loaded(rows),
                Err(error) => warn_retry_failure(error),
            }
        }
        let StartupSnapshotState::Loaded(mut rows) = snapshot else {
            return;
        };
        let mut owed = None;
        let mut retry = None;
        let mut retry_at = None;
        status.mark_changed();
        loop {
            let (permit, registered, retry_step) = tokio::select! {
                biased;
                () = stopped.cancelled() => return,
                // A snapshot retry may have just recovered while the status publisher
                // retired. Finish that registration's duties before observing closure.
                permit = registered_changes.next_reconnect() => (permit, true, 0),
                changed = status.changed() => {
                    if changed.is_err() {return;}
                    let ended = status.borrow_and_update().status == MessageSystemStatus::EnrollmentEnded;
                    if ended && self.registered_link().is_err()
                        && let Some(enrollment) = self.calls.ended_enrollment()
                            .or_else(||last_link.take().map(|link|link.enrollment().clone())) {
                        self.retire_enrollment(&enrollment,&close_local).await;
                    }
                    continue;
                }
                permit = pushes.changed() => (permit, false, 0),
                _ = switchboard_message_system::OwedWorkSlot::wait_if_present(owed.as_ref()) => {
                    let Some((permit, step)) = retry.take() else {continue};
                    (Some(permit), false, step)
                }
                () = wait_recovery_retry(self.clock.as_ref(), retry_at) => {
                    let Some((permit, step)) = retry.take() else {continue};
                    retry_at = None;
                    (Some(permit), false, step)
                }
            };
            let Some(permit) = permit else { return };
            let link = permit.link();
            if self.registered_link().ok().as_ref() != Some(link) {
                continue;
            }
            if retry_step == 0 {
                owed = None;
            }
            retry = None;
            retry_at = None;
            if registered {
                if let Some(previous) = &last_link
                    && !same_enrollment(previous, link)
                {
                    self.retire_enrollment(previous.enrollment(), &close_local)
                        .await;
                }
                last_link = Some(link.clone());
            }
            if registered || !rows.is_empty() {
                rows = self.recover_startup_rows(link, rows, &close_local).await;
            }
            let sync = self
                .sync_session_controls(&permit, &close_local, &close_reversible, &reopen)
                .await;
            if let Err(error) = &sync {
                tracing::warn!(%error, "session control recovery incomplete, keeping unconfirmed closures");
            }
            if (sync.is_err() || !rows.is_empty())
                && self.registered_link().ok().as_ref() == Some(link)
            {
                if let Some(delay) = crate::EVENT_RETRIES.get(retry_step) {
                    retry_at = Some(self.clock.monotonic_now().after(*delay));
                    retry = Some((permit, retry_step + 1));
                } else {
                    if owed.is_none() {
                        owed = self.calls.owed_work_slot();
                    }
                    if let Some(slot) = &owed {
                        slot.after_fast_retries((), self.clock.monotonic_now());
                    }
                    retry = Some((permit, retry_step));
                }
            } else {
                owed = None;
            }
            #[cfg(test)]
            self.walk_finished.notify_one();
        }
    }

    async fn recover_startup_rows<Close: Future<Output = ()>>(
        &self,
        link: &RegisteredWorkLink,
        rows: Vec<StartupRegistration>,
        close_local: &impl Fn(SessionRef) -> Close,
    ) -> Vec<StartupRegistration> {
        let mut waiting = Vec::new();
        for mut pending in rows {
            if let Some(next) = self.recover_startup_row(link, &pending, close_local).await {
                pending.duty = next;
                waiting.push(pending);
            }
        }
        waiting
    }

    async fn recover_startup_row<Close: Future<Output = ()>>(
        &self,
        link: &RegisteredWorkLink,
        pending: &StartupRegistration,
        close_local: &impl Fn(SessionRef) -> Close,
    ) -> Option<StartupDuty> {
        let StartupRegistration {
            target,
            attachment,
            duty,
        } = pending;
        if replacement_for(attachment, link) {
            let ending = match duty {
                StartupDuty::Validate(binding) | StartupDuty::VerifySaved(binding) => {
                    ProviderSessionEnding::EnrollmentEnded {
                        central_session_id: binding.central_session_id.clone(),
                    }
                }
                StartupDuty::EndBinding(central_session_id) => {
                    ProviderSessionEnding::EnrollmentEnded {
                        central_session_id: central_session_id.clone(),
                    }
                }
                StartupDuty::Register(_) | StartupDuty::CleanUncertain(_) => {
                    ProviderSessionEnding::Unbound
                }
            };
            let central_for_delete = match &ending {
                ProviderSessionEnding::Unbound => None,
                ProviderSessionEnding::EnrollmentEnded { central_session_id }
                | ProviderSessionEnding::Settled {
                    central_session_id, ..
                } => Some(central_session_id),
            };
            self.delete_credential_for(target, central_for_delete).await;
            let retired = self
                .store
                .lock()
                .await
                .settle_provider_registration(target, attachment, &ending, self.now_ms())
                .await;
            if retired.is_err() {
                return Some(duty.clone());
            }
            self.read_custody.checked(target);
            if matches!(retired, Ok(true)) {
                self.forget_registration(target);
                close_local(target.clone()).await;
            }
            return None;
        }
        if !attachment_uses_link(attachment, link) {
            return Some(duty.clone());
        }
        match duty {
            StartupDuty::Register(launch) if launch.central_grant_origin => {
                let Ok(agent_session_id) = String::from(target.session_id.clone()).try_into()
                else {
                    return Some(duty.clone());
                };
                // The original grant was single-use. The link after restart is healthy.
                if self
                    .end(
                        link,
                        target,
                        attachment,
                        EndSessionTarget::Address { agent_session_id },
                        RouterEndCause::GivenUp {},
                    )
                    .await
                    .is_err()
                {
                    return Some(duty.clone());
                }
                self.read_custody.checked(target);
                close_local(target.clone()).await;
                None
            }
            StartupDuty::Register(launch) => {
                let Ok(creator) = self.recover_creator(link, &launch.creator).await else {
                    return Some(duty.clone());
                };
                #[cfg(any(test, feature = "test-support"))]
                self.before_recovery.reached().await;
                match self
                    .register(
                        link,
                        target,
                        attachment,
                        launch.clone(),
                        creator,
                        RegistrationAttempt::CrashRecovery,
                    )
                    .await
                {
                    Err(
                        RegisterFailure::Refused(RegistrationFailure::LinkChanged)
                        | RegisterFailure::KeyUnavailableBeforeSend,
                    ) => Some(duty.clone()),
                    Err(RegisterFailure::EndPending(RegistrationEndDuty::PossiblyWritten {
                        originating_link,
                        ..
                    })) => Some(StartupDuty::CleanUncertain(originating_link)),
                    Err(RegisterFailure::VerifySaved(binding)) => {
                        Some(StartupDuty::VerifySaved(binding))
                    }
                    Err(RegisterFailure::EndPending(RegistrationEndDuty::UncommittedBinding(
                        id,
                    ))) => Some(StartupDuty::EndBinding(id)),
                    _ => None,
                }
            }
            StartupDuty::VerifySaved(expected) => {
                let reopened = self
                    .store
                    .lock()
                    .await
                    .reopen_registration_state(target)
                    .await;
                match reopened.map(|state| save_disposition(state, attachment, expected)) {
                    Ok(SaveDisposition::Launched) => {
                        self.delete_credential_for(target, Some(&expected.central_session_id))
                            .await;
                        self.end_unreadable_binding(
                            link,
                            pending,
                            &expected.central_session_id,
                            close_local,
                        )
                        .await
                    }
                    Ok(SaveDisposition::Committed) => {
                        let reopened_credential = {
                            self.credentials
                                .lock()
                                .await
                                .reopen_session_credential_by_central_id(
                                    &expected.central_session_id,
                                )
                                .await
                        };
                        match reopened_credential {
                            Ok(Some(_)) => {
                                self.ensure_session_header(
                                    target,
                                    attachment,
                                    &expected.central_session_id,
                                )
                                .await;
                                None
                            }
                            Ok(None) => {
                                self.end_unreadable_binding(
                                    link,
                                    pending,
                                    &expected.central_session_id,
                                    close_local,
                                )
                                .await
                            }
                            Err(_) => Some(duty.clone()),
                        }
                    }
                    Ok(SaveDisposition::Other) => None,
                    Err(_) => Some(duty.clone()),
                }
            }
            StartupDuty::Validate(binding) => {
                // If a previous run already received the settlement, catch-up
                // owns the remaining local work, even if the secret is gone.
                match self.store.lock().await.awaiting_settlement(target).await {
                    Ok(true) => return None,
                    Err(_) => return Some(duty.clone()),
                    Ok(false) => {}
                }
                match self.open_binding(target, attachment, binding).await {
                    Ok(_) => {
                        self.read_custody.checked(target);
                        None
                    }
                    Err(OpenBindingFailure::Transient(_)) => Some(duty.clone()),
                    Err(OpenBindingFailure::Permanent(_)) => {
                        self.end_unreadable_binding(
                            link,
                            pending,
                            &binding.central_session_id,
                            close_local,
                        )
                        .await
                    }
                }
            }
            StartupDuty::EndBinding(central_session_id) => {
                self.end_unreadable_binding(link, pending, central_session_id, close_local)
                    .await
            }
            StartupDuty::CleanUncertain(originating_link) => {
                let Ok(agent_session_id) = String::from(target.session_id.clone()).try_into()
                else {
                    return None;
                };
                if self
                    .end_uncertain_start(originating_link, target, attachment, agent_session_id)
                    .await
                    .is_err()
                {
                    return Some(duty.clone());
                }
                None
            }
        }
    }

    async fn end_unreadable_binding<Close: Future<Output = ()>>(
        &self,
        link: &RegisteredWorkLink,
        pending: &StartupRegistration,
        central_session_id: &CentralSessionId,
        close_local: &impl Fn(SessionRef) -> Close,
    ) -> Option<StartupDuty> {
        let end_target = EndSessionTarget::CentralId {
            session_id: central_session_id.clone(),
            attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
        };
        if self
            .end(
                link,
                &pending.target,
                &pending.attachment,
                end_target,
                RouterEndCause::GivenUp {},
            )
            .await
            .is_err()
        {
            return Some(StartupDuty::EndBinding(central_session_id.clone()));
        }
        self.read_custody.checked(&pending.target);
        close_local(pending.target.clone()).await;
        None
    }

    // An owner grant is saved as RouterOperator. An existing Person row therefore
    // cannot pass D95 creator equality. A missing parent never becomes an operator.
    async fn recover_creator(
        &self,
        link: &RegisteredWorkLink,
        creator: &ProviderRegistrationCreator,
    ) -> Result<SessionCreator, RegistrationFailure> {
        let ProviderRegistrationCreator::Session { central_session_id } = creator else {
            return Ok(SessionCreator::RouterOperator {});
        };
        let rows = self
            .store
            .lock()
            .await
            .unsettled_provider_registrations()
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        for (target, state) in rows {
            if let ProviderRegistrationState::Registered {
                attachment,
                binding,
            } = state
                && &binding.central_session_id == central_session_id
                && attachment_uses_link(&attachment, link)
            {
                let secret = self
                    .open_binding(&target, &attachment, &binding)
                    .await
                    .map_err(OpenBindingFailure::into_registration_failure)?;
                return Ok(SessionCreator::Session {
                    session_id: central_session_id.clone(),
                    presented: PresentedSessionSecret::Secret { secret },
                });
            }
        }
        let secret = self
            .interactive_sessions()
            .creator_secret_by_central_id(link, central_session_id)
            .await?
            .ok_or(RegistrationFailure::Authority)?;
        Ok(SessionCreator::Session {
            session_id: central_session_id.clone(),
            presented: PresentedSessionSecret::Secret { secret },
        })
    }

    async fn retire_enrollment<Close: Future<Output = ()>>(
        &self,
        enrollment: &WorkLinkEnrollment,
        close_local: &impl Fn(SessionRef) -> Close,
    ) {
        let Ok(rows) = self
            .store
            .lock()
            .await
            .unsettled_provider_registrations()
            .await
        else {
            return;
        };
        for (target, state) in rows {
            let (attachment, ending) = match state {
                ProviderRegistrationState::Launched { attachment, .. } => {
                    (attachment, ProviderSessionEnding::Unbound)
                }
                ProviderRegistrationState::Registered {
                    attachment,
                    binding,
                } => (
                    attachment,
                    ProviderSessionEnding::EnrollmentEnded {
                        central_session_id: binding.central_session_id,
                    },
                ),
                _ => continue,
            };
            if !attachment_uses_enrollment(&attachment, enrollment) {
                continue;
            }
            let central_for_delete = match &ending {
                ProviderSessionEnding::Unbound => None,
                ProviderSessionEnding::EnrollmentEnded { central_session_id }
                | ProviderSessionEnding::Settled {
                    central_session_id, ..
                } => Some(central_session_id),
            };
            self.delete_credential_for(&target, central_for_delete)
                .await;
            let settled = self
                .store
                .lock()
                .await
                .settle_provider_registration(&target, &attachment, &ending, self.now_ms())
                .await;
            if matches!(settled, Ok(true)) {
                self.forget_registration(&target);
                close_local(target).await;
            }
        }
    }
}

fn same_enrollment(first: &RegisteredWorkLink, second: &RegisteredWorkLink) -> bool {
    first.enrollment() == second.enrollment()
}

#[cfg(test)]
#[path = "provider_registration_recovery_test.rs"]
mod tests;

#[cfg(test)]
#[path = "provider_registration_codex_recovery_test.rs"]
mod codex_recovery_tests;

#[cfg(test)]
#[path = "central_grant_recovery_test.rs"]
mod central_grant_recovery_tests;
