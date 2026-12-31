//! Open, configure and activate one scripted binding.
use super::{
    AcceptedRunSettings, ActivationRefusal, ActivationSetup, Arc, CapabilityReport, CloseAttempt,
    CloseFact, CreateAttempt, CreatedSetupFact, CreatedSetupReport, HarnessSessionId, Held,
    LIVE_TEXT, LifecycleRefusal, LifecycleReply, OpenAttempt, OpenRequest, OpeningFact, Ordering,
    OwnerHarnessBinding, OwnerHarnessPayloads, PausedReplay, PermissionModeReport, REPLAY_TEXTS,
    ReplayCompleteness, ReplyAdmission, RestoreLoadReadback, RestoreSettingRefusal, RestoreVia,
    RestoredMode, RestoredOpening, RunAttempt, RunRetirement, SCRIPTED_SESSION, ScriptObservation,
    ScriptedBinding, SessionCreatedSetupFact, SessionGeneration, SessionLifecycleFact,
    SessionLifecyclePort, SessionObservation, SessionSettings, SettingAttempt, SettingFact,
    SetupReport, SkillView, StreamTurn, TurnMembership, item_event, lock, record, require_held,
    setup_report,
};

impl OwnerHarnessBinding<OwnerHarnessPayloads> for ScriptedBinding {
    fn open(
        &mut self,
        request: OpenRequest,
        reply: LifecycleReply<OpeningFact>,
        events: SessionLifecyclePort,
        retired: RunRetirement,
    ) -> Result<(), LifecycleRefusal> {
        match request {
            OpenRequest::Create { owner, attempt, .. } if owner == self.address => {
                lock(&self.state).held = Some(OpenAttempt::Create(attempt));
                record(&self.journal, ScriptObservation::CreateOpened(attempt));
                reply.send(OpeningFact::Created {
                    attempt,
                    session: HarnessSessionId(SCRIPTED_SESSION.into()),
                });
            }
            OpenRequest::Restore {
                owner,
                run,
                session,
                via,
                ..
            } if owner == self.address
                && (session.0 == SCRIPTED_SESSION
                    || self.controls.additional_session == Some(session.0.as_str())) =>
            {
                let state = self.state.clone();
                let journal = self.journal.clone();
                let capture = self.replay;
                let pause_replay = self.controls.pause_replay.clone();
                let history_source = self.controls.history.clone();
                self.tasks.spawn(async move {
                    let open = async {
                        let readback = RestoreLoadReadback {
                            model: None,
                            effort: None,
                            fast_fallback_application: None,
                            catalogue: Arc::default(),
                            router_auto_requested: false,
                            mode: RestoredMode::Observed,
                            fast_on: None,
                        };
                        let opening = match via {
                            RestoreVia::Load => {
                                let pause = lock(&pause_replay).take();
                                if let Some(pause) = pause {
                                    let old_capture = PausedReplay {
                                        run,
                                        captured: vec![item_event(REPLAY_TEXTS[0])],
                                        readback,
                                        events,
                                        reply,
                                    };
                                    let _observer_gone = pause.send(old_capture);
                                    std::future::pending::<()>().await;
                                    return;
                                }
                                let history = if let Some(turns) = &history_source {
                                    let (projection, replayed) = turns.load();
                                    let mut guard = lock(&state);
                                    guard.projection = Some(projection);
                                    guard.sent_flat.extend(replayed.iter().filter_map(|step| {
                                        match step {
                                            SessionObservation::Event(event) => Some(event.clone()),
                                            SessionObservation::Item(_) => None,
                                        }
                                    }));
                                    replayed
                                } else {
                                    match capture.capture() {
                                        Ok(replay) => replay
                                            .into_iter()
                                            .map(SessionObservation::Event)
                                            .collect(),
                                        Err(failure) => {
                                            record(&journal, ScriptObservation::ReplayLost(run));
                                            reply.send(OpeningFact::RestoreFailed { run, failure });
                                            return;
                                        }
                                    }
                                };
                                if events
                                    .send(SessionLifecycleFact::Replay { run, history })
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                                record(&journal, ScriptObservation::Replayed(run));
                                RestoredOpening::Loaded {
                                    readback,
                                    accepted_mode_fallback: None,
                                    replay: ReplayCompleteness::Complete,
                                }
                            }
                            RestoreVia::Resume => RestoredOpening::Resumed {
                                readback,
                                accepted_mode_fallback: None,
                            },
                        };
                        lock(&state).held = Some(OpenAttempt::Restore(run));
                        reply.send(OpeningFact::Restored { run, opening });
                    };
                    tokio::select! {
                        biased;
                        () = retired => {}
                        () = open => {}
                    }
                });
            }
            _ => return Err(LifecycleRefusal::AttemptMismatch),
        }
        Ok(())
    }

    fn configure_created(
        &self,
        attempt: CreateAttempt,
        reply: LifecycleReply<SessionCreatedSetupFact>,
        _retired: RunRetirement,
    ) -> Result<(), LifecycleRefusal> {
        require_held(&self.state, OpenAttempt::Create(attempt))?;
        record(&self.journal, ScriptObservation::Configured(attempt));
        reply.send(CreatedSetupFact::Configured {
            attempt,
            report: Box::new(CreatedSetupReport {
                setup: setup_report(),
                catalogue: Arc::default(),
                effective_settings: Default::default(),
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
        _attempt: SettingAttempt,
        _reserve: &mut dyn FnMut() -> ReplyAdmission<SettingFact>,
    ) -> Result<(), RestoreSettingRefusal> {
        Err(RestoreSettingRefusal::Harness(
            LifecycleRefusal::OperationNotOffered,
        ))
    }

    fn close(
        &self,
        run: RunAttempt<CloseAttempt>,
        reply: LifecycleReply<CloseFact>,
    ) -> Result<(), LifecycleRefusal> {
        if lock(&self.state).active != Some(run.generation) {
            return Err(LifecycleRefusal::RouteUnavailable);
        }
        if self.controls.close_not_offered {
            record(&self.journal, ScriptObservation::CloseNotOffered(run));
            reply.send(CloseFact::NotOffered { run });
        } else {
            record(&self.journal, ScriptObservation::Closed(run));
            reply.send(CloseFact::Closed { run });
        }
        Ok(())
    }

    fn opening_is_held(&self, attempt: OpenAttempt) -> Held {
        match require_held(&self.state, attempt) {
            Ok(()) => Held::Held,
            Err(refusal) => Held::NotHeld(refusal),
        }
    }

    fn accept_settings(
        &self,
        attempt: OpenAttempt,
        _accepted: &AcceptedRunSettings,
        _restore_notices: &[String],
    ) -> Result<SetupReport<CapabilityReport, SessionSettings>, LifecycleRefusal> {
        require_held(&self.state, attempt)?;
        Ok(setup_report())
    }

    fn activate(
        &self,
        setup: ActivationSetup,
        _accepted: AcceptedRunSettings,
        events: SessionLifecyclePort,
        retired: RunRetirement,
    ) -> Result<(), ActivationRefusal> {
        let (attempt, run) = match setup {
            ActivationSetup::Created {
                attempt,
                generation,
            } => (OpenAttempt::Create(attempt), generation),
            ActivationSetup::Restored(run) => (OpenAttempt::Restore(run), run.generation),
        };
        {
            let mut state = lock(&self.state);
            if state.held != Some(attempt) {
                return Err(ActivationRefusal::OpeningNotHeld);
            }
            state.held = None;
            if self
                .controls
                .refuse_next_activation
                .swap(false, Ordering::SeqCst)
            {
                let reason = ActivationRefusal::OpeningNotHeld;
                record(
                    &self.journal,
                    ScriptObservation::ActivationRefused(setup, reason),
                );
                return Err(reason);
            }
            state.active = Some(run);
            state.run_events = Some(events.clone());
        }
        record(&self.journal, ScriptObservation::Activated(setup));
        // The live updates continue the projection the load opened, as the ACP reader does.
        let live =
            self.controls.history.as_ref().map(|turns| {
                let mut guard = lock(&self.state);
                let mut projection = guard.projection.take().unwrap_or_else(|| turns.fresh());
                let facts = projection.activate(run);
                for fact in &facts {
                    if let SessionLifecycleFact::StreamFlush { observations, .. } = fact {
                        guard
                            .sent_flat
                            .extend(observations.iter().filter_map(
                                |observation| match observation {
                                    SessionObservation::Event(event) => Some(event.clone()),
                                    SessionObservation::Item(_) => None,
                                },
                            ));
                    }
                }
                guard.projection = Some(projection);
                facts
            });
        let journal = self.journal.clone();
        self.tasks.spawn(async move {
            let stream = async {
                let view = SkillView::Available {
                    skills: vec![],
                    errors: vec![],
                };
                if events
                    .send(SessionLifecycleFact::SkillView {
                        run,
                        view: view.into(),
                    })
                    .await
                    .is_err()
                {
                    return;
                }
                record(&journal, ScriptObservation::SkillsReported);
                let Some(live) = live else {
                    if events
                        .send(SessionLifecycleFact::StreamFlush {
                            run,
                            turn: StreamTurn::Observed(None),
                            observations: vec![SessionObservation::Event(item_event(LIVE_TEXT))],
                        })
                        .await
                        .is_ok()
                    {
                        record(&journal, ScriptObservation::LiveReported);
                    }
                    return;
                };
                for fact in live {
                    if events.send(fact).await.is_err() {
                        return;
                    }
                }
                record(&journal, ScriptObservation::LiveReported);
            };
            tokio::select! {
                biased;
                () = retired => {}
                () = stream => {}
            }
        });
        Ok(())
    }

    fn use_settings(&self, generation: SessionGeneration, _accepted: AcceptedRunSettings) {
        lock(&self.state).settings_used.push(generation);
    }

    fn admit_again(&self, _run: RunAttempt<CloseAttempt>) {}

    fn retire(&self, generation: SessionGeneration) {
        let mut state = lock(&self.state);
        if state.active == Some(generation) {
            state.active = None;
        }
        if matches!(state.held, Some(OpenAttempt::Restore(run)) if run.generation == generation) {
            state.held = None;
        }
        record(&self.journal, ScriptObservation::Retired(generation));
    }

    fn set_scope(&self, _change: TurnMembership) {}
}
