//! Open under an exact attempt. Publish history before handing the connection to the reader.
// The reader owns both sides of the live socket. Keep its implementations above
// the shared connection, projection and approval types they consume.
#[path = "session/live_session.rs"]
mod live_session;
#[path = "approvals/server_requests.rs"]
pub(crate) mod server_requests;
#[path = "session/turn_work.rs"]
mod turn_work;

#[path = "session/opening.rs"]
mod opening;
use crate::{
    projection::item_projection::session_notice,
    provider::{Active, Binding, ObservedLease, lock},
    session::connection::{Failure, validate_setup},
};
use live_session::Reader;
use opening::{failure_fact, prepare, publish_opening};
use provider_session_machines::harness_lifecycle::{
    SessionCreatedSetupFact, SessionHarnessPayloads, SessionLifecyclePort,
};
use session_event_model::{CapabilityReport, HarnessRequestPayloads, SessionSettings};
use switchboard_harness_contracts::{
    AcceptedRunSettings, ActivationRefusal, ActivationSetup, CloseAttempt, CloseFact,
    CreateAttempt, CreatedSetupFact, CreatedSetupReport, FastRequest, Held, LifecycleRefusal,
    LifecycleReply, OpenAttempt, OpenRequest, OpeningFact, OwnerHarnessBinding,
    PermissionModeReport, ProviderSettingKind, ReplyAdmission, RequestedProviderSettings,
    RestoreModeOutcome, RestoreSettingOutcome, RestoreSettingRefusal, RestoreVia, RunAttempt,
    RunRetirement, SessionGeneration, SettingAttempt, SettingFact, SettingObservation, SetupReport,
    TransportRun, TurnMembership,
};
use tokio::sync::mpsc;

pub fn capabilities() -> CapabilityReport {
    CapabilityReport {
        load: true,
        resume: true,
        list: true,
        fork: true,
        modes: true,
        config_options: true,
        prompt_content: session_event_model::PromptContentCapabilities {
            image: true,
            ..Default::default()
        },
        steer: true,
        elicitation: true,
        usage: true,
        ..Default::default()
    }
}
impl<P: HarnessRequestPayloads> OwnerHarnessBinding<SessionHarnessPayloads<P::Context>>
    for Binding<P>
{
    fn open(
        &mut self,
        request: OpenRequest,
        reply: LifecycleReply<OpeningFact>,
        events: SessionLifecyclePort,
        retired: RunRetirement,
    ) -> Result<(), LifecycleRefusal> {
        let (owner, attempt, session, via, setup, mut requested) = match request {
            OpenRequest::Create {
                owner,
                attempt,
                setup,
                requested,
                ..
            } => (
                owner,
                OpenAttempt::Create(attempt),
                None,
                RestoreVia::Resume,
                setup,
                requested,
            ),
            OpenRequest::Restore {
                recreate_if_empty: _,
                owner,
                run,
                session,
                via,
                setup,
                requested_mode,
                requested_model,
                requested_effort,
            } => (
                owner,
                OpenAttempt::Restore(run),
                Some(session),
                via,
                setup,
                RequestedProviderSettings {
                    mode: requested_mode,
                    model: requested_model,
                    effort: requested_effort,
                    fast: FastRequest::Leave,
                },
            ),
        };
        if setup.work_roots.router_auto
            && requested.mode.as_deref()
                == Some(switchboard_harness_contracts::AUTO_PERMISSION_MODE)
        {
            requested.mode = None;
        }
        if session.is_none()
            && (matches!(requested.fast, FastRequest::Explicit(_))
                || !matches!(requested.mode.as_deref(), None | Some("default" | "plan")))
        {
            return Err(LifecycleRefusal::SettingValueNotOffered);
        }
        if owner != self.owner {
            return Err(LifecycleRefusal::AttemptMismatch);
        }
        validate_setup(&setup, &self.inputs)?;
        let route = self.route.clone();
        let inputs = self.inputs.clone();
        let stopped = {
            let mut state = lock(&route);
            if state.stopped.is_cancelled() {
                return Err(LifecycleRefusal::ConnectionRetired);
            }
            if state.active.is_some() {
                return Err(LifecycleRefusal::OpeningActive);
            }
            if state.opening.is_some() || state.held.is_some() {
                return Err(LifecycleRefusal::OpeningInProgress);
            }
            if state.session.is_some() && state.session != session {
                return Err(LifecycleRefusal::AttemptMismatch);
            }
            let signal = state.stopped.child_token();
            state.opening = Some((attempt, signal.clone()));
            signal
        };
        self.tasks.spawn(async move {
            let open = async {
                let held = router_clock::timeout(
                    inputs.clock.as_ref(),
                    std::time::Duration::from_secs(60),
                    prepare(
                        inputs.clone(),
                        attempt,
                        session,
                        setup,
                        &requested,
                        (via == RestoreVia::Load).then(|| events.clone()),
                    ),
                )
                .await
                .map_err(|_| Failure::Lost)??;
                publish_opening(held, via, events, requested).await
            };
            let result = tokio::select! {
                biased;
                () = stopped.cancelled() => None,
                () = retired => None,
                result = open => Some(result),
            };
            let mut state = lock(&route);
            if stopped.is_cancelled() || state.opening.as_ref().map(|(id, _)| *id) != Some(attempt)
            {
                return;
            }
            state.opening = None;
            let fact = match result {
                None => return,
                Some(Ok((held, fact))) => {
                    state.session = Some(held.session.clone());
                    state.held = Some(held);
                    fact
                }
                Some(Err(error)) => failure_fact(attempt, error, &inputs),
            };
            drop(state);
            reply.send(fact);
        });
        Ok(())
    }
    fn configure_created(
        &self,
        attempt: CreateAttempt,
        reply: LifecycleReply<SessionCreatedSetupFact>,
        _retired: RunRetirement,
    ) -> Result<(), LifecycleRefusal> {
        let state = lock(&self.route);
        let held = state
            .held
            .as_ref()
            .filter(|h| h.attempt == OpenAttempt::Create(attempt))
            .ok_or(LifecycleRefusal::OpeningNotHeld)?;
        let setup = held.settings.report(capabilities());
        let catalogue = held.settings.record();
        let effective_settings = held.settings.catalog.effective_settings();
        let router_auto_requested = held.setup.work_roots.router_auto;
        drop(state);
        reply.send(CreatedSetupFact::Configured {
            attempt,
            report: Box::new(CreatedSetupReport {
                setup,
                catalogue,
                effective_settings,
                permission_mode: PermissionModeReport::default(),
                router_auto_requested,
                keep_fast_off: false,
                failed_setting: None,
            }),
        });
        Ok(())
    }
    fn put_setting_back(
        &self,
        attempt: SettingAttempt,
        reserve: &mut dyn FnMut() -> ReplyAdmission<SettingFact>,
    ) -> Result<(), RestoreSettingRefusal> {
        use RestoreSettingRefusal::Harness;
        let SettingAttempt {
            restore,
            setting,
            value,
            ..
        } = attempt;
        if setting.kind == ProviderSettingKind::Fast {
            return Err(Harness(LifecycleRefusal::SettingValueNotOffered));
        }
        let mut state = lock(&self.route);
        let held = state
            .held
            .as_mut()
            .filter(|h| h.attempt == OpenAttempt::Restore(restore))
            .ok_or(Harness(LifecycleRefusal::OpeningNotHeld))?;
        let ReplyAdmission::Reserved(reply) = reserve() else {
            return Err(RestoreSettingRefusal::ReplyReservation);
        };
        let observation = held.settings.apply(setting.kind, value);
        let catalogue = Some(held.settings.record());
        drop(state);
        let fact = if setting.kind == ProviderSettingKind::Mode {
            let outcome = match observation {
                SettingObservation::AppliedWithReadback(readback) => {
                    RestoreModeOutcome::Confirmed(readback.value)
                }
                SettingObservation::Refused { current, .. } => {
                    RestoreModeOutcome::Refused { current }
                }
                _ => RestoreModeOutcome::Unconfirmed,
            };
            SettingFact::Mode {
                restore,
                setting,
                outcome,
                catalogue,
            }
        } else {
            let outcome = match observation {
                SettingObservation::AppliedWithReadback(readback) => {
                    RestoreSettingOutcome::Confirmed(readback.value)
                }
                SettingObservation::Refused { .. } => RestoreSettingOutcome::Rejected {
                    reason: "setting is no longer offered".into(),
                },
                _ => RestoreSettingOutcome::Unconfirmed,
            };
            SettingFact::Setting {
                restore,
                setting,
                outcome,
                catalogue,
            }
        };
        reply.send(fact);
        Ok(())
    }
    fn close(
        &self,
        attempt: RunAttempt<CloseAttempt>,
        reply: LifecycleReply<CloseFact>,
    ) -> Result<(), LifecycleRefusal> {
        reply.send(CloseFact::NotOffered { run: attempt });
        Ok(())
    }
    fn opening_is_held(&self, attempt: OpenAttempt) -> Held {
        if lock(&self.route)
            .held
            .as_ref()
            .is_some_and(|h| h.attempt == attempt)
        {
            Held::Held
        } else {
            Held::NotHeld(LifecycleRefusal::OpeningNotHeld)
        }
    }
    fn accept_settings(
        &self,
        attempt: OpenAttempt,
        _: &AcceptedRunSettings,
        restore_notices: &[String],
    ) -> Result<SetupReport<CapabilityReport, SessionSettings>, LifecycleRefusal> {
        let mut state = lock(&self.route);
        let held = state
            .held
            .as_mut()
            .filter(|h| h.attempt == attempt)
            .ok_or(LifecycleRefusal::OpeningNotHeld)?;
        held.settings.restore_notices = restore_notices.to_vec();
        Ok(held.settings.report(capabilities()))
    }
    fn activate(
        &self,
        setup: ActivationSetup,
        accepted: AcceptedRunSettings,
        events: SessionLifecyclePort,
        retired: RunRetirement,
    ) -> Result<(), ActivationRefusal> {
        let (attempt, generation) = match setup {
            ActivationSetup::Created {
                attempt,
                generation,
            } => (OpenAttempt::Create(attempt), generation),
            ActivationSetup::Restored(run) => (OpenAttempt::Restore(run), run.generation),
        };
        let run = TransportRun {
            incarnation: self.owner.incarnation,
            generation,
        };
        let mut state = lock(&self.route);
        if state.active.is_some() {
            return Err(ActivationRefusal::AlreadyActive);
        }
        if state.stopped.is_cancelled() {
            return Err(ActivationRefusal::ConnectionRetired);
        }
        if state
            .held
            .as_ref()
            .is_none_or(|held| held.attempt != attempt)
        {
            return Err(ActivationRefusal::OpeningNotHeld);
        }
        let mut held = state.held.take().ok_or(ActivationRefusal::OpeningNotHeld)?;
        let (sender, receiver) = mpsc::channel(32);
        let cancel = state.stopped.child_token();
        state.ledger.open_run(run, held.session.0.clone());
        state.ledger.activate_run(run);
        let observed_lease = ObservedLease::default();
        state.active = Some(Active {
            skills: held.skills.clone(),
            observed_lease: observed_lease.clone(),
            run,
            sender,
            cancel: cancel.clone(),
            settings: accepted,
        });
        drop(state);
        if let Some(claim) = held.connection.server.claim.take() {
            claim.settle(&held.session)
        }
        let owner = self.events.clone();
        let approvals = self.approvals.clone();
        let policy = self.policy.clone();
        self.tasks.spawn(async move {
            let notices = std::mem::take(&mut held.settings.restore_notices);
            let mut reader = Reader::new(run, held, events, approvals, policy, observed_lease);
            let drive = async {
                for text in notices {
                    let key = (reader.held.connection.inputs.next_id)().to_string();
                    if reader
                        .flush(None, session_notice(&key, text))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                reader.drive(receiver, owner).await;
            };
            tokio::select! {
                biased;
                () = cancel.cancelled() => {},
                () = retired => {},
                () = drive => {},
            }
            reader.end_requests(false);
            reader.unsubscribe().await;
        });
        Ok(())
    }
    fn use_settings(&self, generation: SessionGeneration, accepted: AcceptedRunSettings) {
        if let Some(active) = lock(&self.route)
            .active
            .as_mut()
            .filter(|a| a.run.generation == generation)
        {
            active.settings = accepted
        }
    }
    fn admit_again(&self, _: RunAttempt<CloseAttempt>) {}
    fn retire(&self, generation: SessionGeneration) {
        let run = TransportRun {
            incarnation: self.owner.incarnation,
            generation,
        };
        let mut state = lock(&self.route);
        if state.active.as_ref().is_some_and(|a| a.run == run)
            && let Some(active) = state.active.take()
        {
            active.cancel.cancel()
        }
        if state.held.as_ref().is_some_and(
            |h| matches!(h.attempt,OpenAttempt::Restore(r) if r.generation==generation),
        ) {
            state.held.take();
        }
        if state
            .opening
            .as_ref()
            .is_some_and(|(attempt, _)| match attempt {
                OpenAttempt::Restore(r) => r.generation == generation,
                OpenAttempt::Create(_) => state.active.is_none(),
            })
            && let Some((_, signal)) = state.opening.take()
        {
            signal.cancel()
        }
        state.ledger.retire_run(run);
        let session = state.session.clone();
        drop(state);
        if let Some(id) = session {
            self.approvals.retire_run(&id.0, run)
        }
    }
    fn set_scope(&self, change: TurnMembership) {
        let mut state = lock(&self.route);
        state
            .ledger
            .apply_membership(self.owner.incarnation, change);
        let session = state.session.clone();
        drop(state);
        if let Some(id) = session {
            self.approvals
                .apply_membership(&id.0, self.owner.incarnation, change)
        }
    }
}
