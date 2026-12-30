//! Open under an exact attempt. Publish history before handing the connection to the reader.
// The reader owns both sides of the live socket. Keep its implementations above
// the shared connection, projection and approval types they consume.
#[path = "session/live_session.rs"]
mod live_session;
#[path = "approvals/server_requests.rs"]
mod server_requests;
#[path = "session/turn_work.rs"]
mod turn_work;

use crate::{
    projection::{item_projection, thread_history::History},
    provider::{Active, Binding, HeldThread, ObservedLease, lock},
    server_lookup::{CodexServerRequest, ConnectionInputs},
    session::connection::{Connection, Failure, open_parameters},
};
use live_session::Reader;
use provider_session_machines::harness_lifecycle::{
    SessionCreatedSetupFact, SessionHarnessPayloads, SessionLifecyclePort,
};
use serde_json::{Value, json};
use session_event_model::{CapabilityReport, HarnessRequestPayloads, SessionSettings};
use std::{collections::BTreeMap, num::NonZeroUsize, sync::Arc};
use switchboard_harness_contracts::{
    AcceptedRunSettings, ActivationRefusal, ActivationSetup, CloseAttempt, CloseFact,
    CreateAttempt, CreatedSetupFact, CreatedSetupReport, CreationEffect, EffectiveProviderSettings,
    FastRequest, HarnessSessionId, Held, LifecycleFact, LifecycleRefusal, LifecycleReply,
    OpenAttempt, OpenRequest, OpenSetup, OpeningFact, OpeningFailure, OwnerHarnessBinding,
    PermissionModeReport, ProviderWireFailure, ProviderWireFailureKind, ReplayCompleteness,
    ReplyAdmission, RestoreLoadReadback, RestoreSettingRefusal, RestoreVia, RestoredMode,
    RestoredOpening, RunAttempt, RunRetirement, SessionGeneration, SessionObservation,
    SettingAttempt, SettingFact, SetupReport, TransportRun, TurnMembership,
};
use tokio::sync::mpsc;
use vendor_protocol::codex::ThreadStartParams;

fn setup_report() -> SetupReport<CapabilityReport, SessionSettings> {
    SetupReport {
        capabilities: CapabilityReport {
            load: true,
            resume: true,
            list: true,
            steer: true,
            elicitation: true,
            usage: true,
            ..Default::default()
        },
        settings: SessionSettings::default(),
        observed: BTreeMap::new(),
    }
}
async fn prepare(
    inputs: Arc<ConnectionInputs>,
    attempt: OpenAttempt,
    session: Option<HarnessSessionId>,
    setup: OpenSetup,
    params: Value,
) -> Result<HeldThread, Failure> {
    let request = session
        .clone()
        .map_or_else(|| inputs.new_request(), CodexServerRequest::Existing);
    let mut connection = Connection::open(inputs, request).await?;
    let (session, history) = if let Some(id) = session {
        connection.resume(&id, params).await?;
        let history = connection.history(&id.0).await?;
        (id, history)
    } else {
        let mut start = params;
        start
            .as_object_mut()
            .ok_or(Failure::Invalid)?
            .insert("ephemeral".into(), json!(false));
        let result = connection.request::<ThreadStartParams>(start).await?;
        let id = result
            .pointer("/thread/id")
            .unwrap_or(&Value::Null)
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or(Failure::Invalid)?;
        (HarnessSessionId(id.into()), History::default())
    };
    Ok(HeldThread {
        attempt,
        session,
        connection,
        history,
        setup,
    })
}
fn failure_fact(attempt: OpenAttempt, error: Failure, inputs: &ConnectionInputs) -> OpeningFact {
    let coded = |kind, code| ProviderWireFailure {
        kind,
        code,
        correlation_id: (inputs.next_id)(),
    };
    let failure = match error {
        Failure::LiveElsewhere => OpeningFailure::Refused(coded(
            ProviderWireFailureKind::Recognized {
                explanation: "live elsewhere",
            },
            -32600,
        )),
        Failure::NotFound => {
            OpeningFailure::ProviderError(coded(ProviderWireFailureKind::SessionNotFound, -32600))
        }
        Failure::Refused(code, _) => {
            OpeningFailure::Refused(coded(ProviderWireFailureKind::Rejected, code))
        }
        Failure::Migrated | Failure::Invalid | Failure::Lost => OpeningFailure::OutcomeUnknown,
    };
    match attempt {
        OpenAttempt::Create(attempt) => OpeningFact::CreateFailed {
            attempt,
            remote: if matches!(failure, OpeningFailure::Refused(_)) {
                CreationEffect::None
            } else {
                CreationEffect::Unknown
            },
            failure,
        },
        OpenAttempt::Restore(run) => OpeningFact::RestoreFailed { run, failure },
    }
}
async fn publish_opening(
    mut held: HeldThread,
    via: RestoreVia,
    events: SessionLifecyclePort,
) -> Result<(HeldThread, OpeningFact), Failure> {
    let fact = match held.attempt {
        OpenAttempt::Create(attempt) => OpeningFact::Created {
            attempt,
            session: held.session.clone(),
        },
        OpenAttempt::Restore(run) => {
            let readback = RestoreLoadReadback {
                catalogue: Arc::default(),
                router_auto_requested: false,
                mode: RestoredMode::NotOffered { current: None },
                fast_on: None,
            };
            let opening = match via {
                RestoreVia::Resume => RestoredOpening::Resumed {
                    readback,
                    accepted_mode_fallback: None,
                },
                RestoreVia::Load => {
                    let mut history = Vec::new();
                    // Load publishes the gap with replay. Resume and socket repair
                    // publish it through the live reader instead.
                    if let Some(turn) = held.history.truncated_active_turn.take() {
                        history.extend(
                            item_projection::truncated_turn_notice(&turn)
                                .into_iter()
                                .map(SessionObservation::Item),
                        );
                    }
                    for row in &held.history.items {
                        let done = held.history.is_complete(row);
                        let facts = item_projection::project(&row["item"], done);
                        if facts.is_empty() {
                            held.history.skipped += 1;
                        }
                        history.extend(facts.into_iter().map(SessionObservation::Item));
                    }
                    events
                        .send(LifecycleFact::Replay { run, history })
                        .await
                        .map_err(|_| Failure::Lost)?;
                    let replay = NonZeroUsize::new(held.history.skipped)
                        .map_or(ReplayCompleteness::Complete, |skipped_updates| {
                            ReplayCompleteness::Incomplete { skipped_updates }
                        });
                    RestoredOpening::Loaded {
                        readback,
                        accepted_mode_fallback: None,
                        replay,
                    }
                }
            };
            OpeningFact::Restored { run, opening }
        }
    };
    Ok((held, fact))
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
        let (owner, attempt, session, via, setup) = match request {
            OpenRequest::Create {
                owner,
                attempt,
                setup,
                requested,
                ..
            } => {
                if requested.model.is_some()
                    || requested.mode.is_some()
                    || requested.effort.is_some()
                    || matches!(requested.fast, FastRequest::Explicit(_))
                {
                    return Err(LifecycleRefusal::SettingValueNotOffered);
                }
                (
                    owner,
                    OpenAttempt::Create(attempt),
                    None,
                    RestoreVia::Resume,
                    setup,
                )
            }
            OpenRequest::Restore {
                owner,
                run,
                session,
                via,
                setup,
                requested_mode,
                ..
            } => {
                if requested_mode.is_some() {
                    return Err(LifecycleRefusal::SettingValueNotOffered);
                }
                (owner, OpenAttempt::Restore(run), Some(session), via, setup)
            }
        };
        if owner != self.owner {
            return Err(LifecycleRefusal::AttemptMismatch);
        }
        let params = open_parameters(&setup, &self.inputs)?;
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
                    prepare(inputs.clone(), attempt, session, setup, params),
                )
                .await
                .map_err(|_| Failure::Lost)??;
                publish_opening(held, via, events).await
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
        if self.opening_is_held(OpenAttempt::Create(attempt)) != Held::Held {
            return Err(LifecycleRefusal::OpeningNotHeld);
        }
        reply.send(CreatedSetupFact::Configured {
            attempt,
            report: Box::new(CreatedSetupReport {
                setup: setup_report(),
                catalogue: Arc::default(),
                effective_settings: EffectiveProviderSettings::default(),
                permission_mode: PermissionModeReport::default(),
                router_auto_requested: false,
                keep_fast_off: false,
                failed_setting: None,
            }),
        });
        Ok(())
    }
    fn put_setting_back(
        &self,
        _: SettingAttempt,
        _: &mut dyn FnMut() -> ReplyAdmission<SettingFact>,
    ) -> Result<(), RestoreSettingRefusal> {
        Err(RestoreSettingRefusal::Harness(
            LifecycleRefusal::SettingSetterUnavailable,
        ))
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
    ) -> Result<SetupReport<CapabilityReport, SessionSettings>, LifecycleRefusal> {
        if let Held::NotHeld(reason) = self.opening_is_held(attempt) {
            return Err(reason);
        }
        Ok(setup_report())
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
            let mut reader = Reader::new(run, held, events, approvals, policy, observed_lease);
            tokio::select! {
                biased;
                () = cancel.cancelled() => {},
                () = retired => {},
                () = reader.drive(receiver, owner) => {},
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
