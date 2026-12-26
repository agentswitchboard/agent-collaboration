//! Recovery of the rows present at Host startup and later Central settlements.

use std::{collections::BTreeMap, future::Future, time::Duration};

use central_link_protocol::session_lifecycle_rpc::EndedSessionsSinceRpc;
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{
    EndSessionTarget, EndedSessionsSince, PresentedSessionSecret, RouterEndCause, SessionCreator,
};
use switchboard_message_system::{
    CentralWorkOutcome, MessageSystemObservation, MessageSystemStatus, RegisteredWorkLink,
    WorkLinkEnrollment,
};
use switchboard_session_store_contracts::{
    ProviderRegistrationCreator, ProviderRegistrationState, ProviderSessionEnding,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use workspace_ids::CentralSessionId;

use super::{
    CALL_BUDGET, ProviderSessionRegistration, RegistrationFailure, attachment_uses_enrollment,
    attachment_uses_link,
    registration_state::{
        OpenBindingFailure, RegisterFailure, RegistrationAttempt, RegistrationEndDuty,
        SaveDisposition, StartupDuty, StartupRegistration, StartupSnapshotState, save_disposition,
    },
    replacement_for,
};

const RECONCILE_INTERVAL: Duration = Duration::from_secs(30);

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
        // The install itself wakes readers. Capture any link change they could miss.
        let link_watcher = self.calls.subscribe_registered_link();
        let scope_notifier = self.install_read_scope().await;
        #[cfg(any(test, feature = "test-support"))]
        self.after_scope_install.reached().await;
        let forward_stop = stopped.child_token();
        self.forward_link_changes(link_watcher, scope_notifier, forward_stop.clone(), tasks);
        let forward_guard = forward_stop.drop_guard();
        let (snapshot, initial_scan) = match self.load_startup_snapshot().await {
            Ok(rows) => (StartupSnapshotState::Loaded(rows), Ok(())),
            Err(error) => (StartupSnapshotState::Pending, Err(error)),
        };
        let first_sweep = self.clock.monotonic_now().after(RECONCILE_INTERVAL);
        let registrar = self.clone();
        tasks.spawn(async move {
            let _forward_guard = forward_guard;
            tokio::select! {
                () = stopped.cancelled() => {},
                () = registrar.watch_registrations(
                    snapshot, first_sweep, status, stopped.clone(), warn_retry_failure, (close_local, close_reversible, reopen),
                ) => {},
            }
        });
        initial_scan
    }

    async fn load_startup_snapshot(&self) -> Result<Vec<StartupRegistration>, RegistrationFailure> {
        let mut store = self.store.lock().await;
        let mut rows = store
            .unsettled_provider_registrations()
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        self.read_custody.install(&mut rows);
        self.local_records.seed_from_rows(&rows);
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
        mut next_sweep: router_clock::ClockInstant,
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
        let mut last_link = None;
        loop {
            if stopped.is_cancelled() {
                break;
            }
            if let StartupSnapshotState::Loaded(startup_rows) = &mut snapshot {
                let observation = *status.borrow_and_update();
                if let Ok(link) = self.registered_link() {
                    if let Some(old_link) = last_link.as_ref()
                        && !same_enrollment(old_link, &link)
                    {
                        self.retire_enrollment(old_link.enrollment(), &close_local)
                            .await;
                    }
                    *startup_rows = self
                        .recover_startup_rows(&link, std::mem::take(startup_rows), &close_local)
                        .await;
                    let pending = if last_link.as_ref() != Some(&link) {
                        match self
                            .catch_up_closed_sessions(&link, &close_reversible)
                            .await
                        {
                            Ok(pending) => Some(pending),
                            Err(error) => {
                                tracing::warn!(%error, "closed session recovery incomplete; keeping local closures");
                                None
                            }
                        }
                    } else {
                        None
                    };
                    self.catch_up_endings(&link, &close_local, pending, &reopen)
                        .await;
                    last_link = Some(link);
                } else if observation.status == MessageSystemStatus::EnrollmentEnded {
                    let ending = self
                        .calls
                        .ended_enrollment()
                        .or_else(|| last_link.take().map(|link| link.enrollment().clone()));
                    if let Some(ending) = ending {
                        self.retire_enrollment(&ending, &close_local).await;
                    }
                }

                next_sweep = self.clock.monotonic_now().after(RECONCILE_INTERVAL);
            }
            // Metadata polls also republish the work context. Only a new registered
            // connection should bring recovery forward, even on the same enrollment.
            let new_registration = async {
                loop {
                    let change = registered_changes.changed().await;
                    if change.is_err()
                        || self
                            .registered_link()
                            .is_ok_and(|link| last_link.as_ref() != Some(&link))
                    {
                        break change;
                    }
                }
            };
            tokio::select! {
                biased;
                () = stopped.cancelled() => break,
                changed = status.changed() => if changed.is_err() { break },
                changed = new_registration, if matches!(snapshot, StartupSnapshotState::Loaded(_)) => if changed.is_err() { break },
                () = self.clock.sleep_until(next_sweep) => {},
            }
            if matches!(snapshot, StartupSnapshotState::Pending) {
                match self.load_startup_snapshot().await {
                    Ok(rows) => snapshot = StartupSnapshotState::Loaded(rows),
                    Err(error) => {
                        warn_retry_failure(error);
                        next_sweep = self.clock.monotonic_now().after(RECONCILE_INTERVAL);
                    }
                }
            }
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
                            Ok(Some(_)) => None,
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

    pub(super) async fn catch_up_endings<
        Close: Future<Output = ()>,
        Reopen: Future<Output = ()>,
    >(
        &self,
        link: &RegisteredWorkLink,
        close_local: &impl Fn(SessionRef) -> Close,
        mut pending: Option<crate::session_control_lanes::PendingReopens>,
        reopen: &impl Fn(SessionRef) -> Reopen,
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
        let mut candidates = BTreeMap::new();
        for (target, state) in rows {
            if let ProviderRegistrationState::Registered {
                attachment,
                binding,
            } = state
                && attachment_uses_link(&attachment, link)
            {
                candidates.insert(binding.central_session_id, (target, attachment));
            }
        }
        if candidates.is_empty() && pending.as_ref().is_none_or(|walk| walk.targets.is_empty()) {
            return;
        }
        let Ok(since) = "1970-01-01T00:00:00.000Z".to_owned().try_into() else {
            return;
        };
        let mut request = EndedSessionsSince {
            since,
            after: None,
            limit: Default::default(),
        };
        let deadline = self.clock.monotonic_now().after(CALL_BUDGET);
        loop {
            let CentralWorkOutcome::Answered(page) = self
                .calls
                .call_on::<EndedSessionsSinceRpc>(
                    link,
                    link.enrollment().organization_id.clone(),
                    request.clone(),
                    deadline,
                )
                .await
            else {
                return;
            };
            for session in page.sessions {
                if let Some(walk) = &mut pending
                    && let Some(target) = walk.targets.remove(&session.central_session_id)
                    && !candidates.contains_key(&session.central_session_id)
                {
                    if let Err(error) = self
                        .apply_interactive_ending(link, walk, &target, session)
                        .await
                    {
                        tracing::warn!(%error, "interactive session ending recovery incomplete");
                        return;
                    }
                    close_local(target).await;
                    continue;
                }
                if let Some((target, attachment)) = candidates.get(&session.central_session_id)
                    && session.agent_session_id.as_str() == String::from(target.session_id.clone())
                {
                    let Ok(settlement) = super::calls::stored_settlement(session.settlement) else {
                        return;
                    };
                    let ending = ProviderSessionEnding::Settled {
                        central_session_id: session.central_session_id.clone(),
                        settlement,
                    };
                    // Reopen must see either the registered credential or the
                    // saved ending, never the gap between the two store writes.
                    let lease = self.session_controls.explicit(target).await;
                    self.delete_credential_for(target, Some(&session.central_session_id))
                        .await;
                    let settled = self
                        .store
                        .lock()
                        .await
                        .settle_provider_registration(target, attachment, &ending, self.now_ms())
                        .await;
                    drop(lease);
                    if matches!(settled, Ok(true)) {
                        self.forget_registration(target);
                        close_local(target.clone()).await;
                    }
                    candidates.remove(&session.central_session_id);
                }
            }
            let Some(next) = page.next else {
                if let Some(pending) = pending
                    && let Err(error) = self.apply_confirmed_reopens(link, pending, reopen).await
                {
                    tracing::warn!(%error,"reopened session recovery incomplete");
                }
                return;
            };
            if (candidates.is_empty()
                && pending.as_ref().is_none_or(|walk| walk.targets.is_empty()))
                || next.since < request.since
                || (next.since == request.since
                    && request
                        .after
                        .as_ref()
                        .is_some_and(|after| &next.after <= after))
            {
                return;
            }
            request.since = next.since;
            request.after = Some(next.after);
        }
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
