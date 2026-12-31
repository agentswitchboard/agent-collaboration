use super::{
    AcceptedRunSettings, ActivationRefusal, ActivationSetup, BTreeMap, BridgeError,
    CapabilityReport, ClaudeSdkClient, ClaudeSdkOwnerBinding, CloseAttempt, CloseFact,
    CloseUncertainty, Command, CreateAttempt, CreatedSetupFact, CreatedSetupReport, CreationEffect,
    Effect, FastObserved, FastRequest, HarnessSessionId, Held, HeldSession, LifecycleRefusal,
    LifecycleReply, Method, Notice, ObservedSetting, OpenAttempt, OpenCreateRequest, OpenRequest,
    OpeningFact, OpeningFailure, OpeningRow, Owner, OwnerHarnessBinding, PermissionModeReport,
    Projection, ProviderSettingKind, ProviderSettingsCatalog, ProviderWireFailureKind,
    ReplayCompleteness, ReplyAdmission, RequestedProviderSettings, RestoreLoadReadback,
    RestoreMilestone, RestoreModeOutcome, RestoreOpening, RestoreSettingRefusal, RestoreVia,
    RestoredMode, RestoredOpening, Route, RunAttempt, RunOpening, RunRetirement,
    SessionCreatedSetupFact, SessionGeneration, SessionHarnessPayloads, SessionLifecycleFact,
    SessionLifecyclePort, SessionSettings, SetterWrite, SettingApplication, SettingAttempt,
    SettingEvidence, SettingFact, SettingValueId, Settings, SetupReport, Slot, TurnMembership,
    Uuid, Value, json, locked, reader, report,
};
use crate::protocol::{warn_bridge, wire_failure};
use switchboard_harness_shared_mechanics::reply_carrier;
fn full_access_refused(detail: &str) -> OpeningFailure {
    OpeningFailure::Refused(wire_failure(
        ProviderWireFailureKind::Recognized {
            explanation: "full access requires owner approval before opening this session",
        },
        -32001,
        detail,
    ))
}

fn failure(error: BridgeError) -> OpeningFailure {
    use ProviderWireFailureKind as Kind;
    match error {
        BridgeError::Unauthorized(detail) => full_access_refused(&detail),
        BridgeError::SessionNotFound(detail) => {
            OpeningFailure::Refused(wire_failure(Kind::SessionNotFound, -32004, &detail))
        }
        BridgeError::AuthenticationRequired(detail) => {
            OpeningFailure::Refused(wire_failure(Kind::AuthenticationRequired, -32001, &detail))
        }
        BridgeError::SettingsUnavailable(detail) => OpeningFailure::Refused(wire_failure(
            Kind::Recognized {
                explanation: "Claude settings could not be loaded, so check machine policy and settings before retrying",
            },
            -32003,
            &detail,
        )),
        BridgeError::NotRestored(detail) => OpeningFailure::Refused(wire_failure(
            Kind::Recognized {
                explanation: "not_restored: Claude did not apply the saved settings",
            },
            -32002,
            &detail,
        )),
        BridgeError::Refused(detail) => {
            OpeningFailure::ProviderError(wire_failure(Kind::Rejected, -32000, &detail))
        }
        BridgeError::Unavailable | BridgeError::NodeUnavailable | BridgeError::Installation => {
            warn_bridge("open_disconnected", &error.to_string());
            OpeningFailure::Disconnected
        }
        BridgeError::InvalidFrame | BridgeError::OutcomeUnknown(_) => {
            warn_bridge("open_unknown", &error.to_string());
            OpeningFailure::OutcomeUnknown
        }
    }
}
struct Opening {
    attempt: OpenAttempt,
    params: Value,
    load: bool,
    allowed: bool,
}
impl Owner {
    fn prepare(&self, request: OpenRequest) -> Result<Opening, LifecycleRefusal> {
        if self.stop.is_cancelled() {
            return Err(LifecycleRefusal::ConnectionRetired);
        }
        let stopped = self.stop.child_token();
        let (attempt, setup, settings, kind, session, recreate_if_empty) = match request {
            OpenRequest::Create {
                owner,
                attempt,
                setup,
                requested,
                ..
            } => {
                if owner != self.address {
                    return Err(LifecycleRefusal::AttemptMismatch);
                }
                (
                    OpenAttempt::Create(attempt),
                    setup,
                    requested,
                    "create",
                    attempt.0.to_string(),
                    false,
                )
            }
            OpenRequest::Restore {
                owner,
                run,
                session,
                via,
                setup,
                requested_mode,
                requested_model,
                requested_effort,
                recreate_if_empty,
            } => {
                if owner != self.address {
                    return Err(LifecycleRefusal::AttemptMismatch);
                }
                (
                    OpenAttempt::Restore(run),
                    setup,
                    RequestedProviderSettings {
                        mode: requested_mode,
                        model: requested_model,
                        effort: requested_effort,
                        ..Default::default()
                    },
                    if via == RestoreVia::Load {
                        "load"
                    } else {
                        "resume"
                    },
                    session.0,
                    recreate_if_empty,
                )
            }
        };
        let mut payload = (self.config.setup)(&setup);
        let params = payload.as_object_mut().ok_or(LifecycleRefusal::Encoding)?;

        params.remove("recreateIfEmpty");
        if recreate_if_empty {
            params.insert("recreateIfEmpty".into(), json!(true));
        }
        params.insert("kind".into(), json!(kind));
        params.insert("cwd".into(), json!(setup.cwd));
        params.insert("sessionId".into(), json!(session));
        let mut additional_directories: Vec<_> = setup.scratch_folder.iter().collect();
        for root in &setup.work_roots.roots {
            if !additional_directories.contains(&root) {
                additional_directories.push(root);
            }
        }
        params.insert(
            "additionalDirectories".into(),
            json!(additional_directories),
        );
        for (name, value) in [
            ("permissionMode", &settings.mode),
            ("model", &settings.model),
            ("effort", &settings.effort),
        ] {
            if let Some(value) = value {
                params.insert(name.into(), json!(value));
            }
        }
        if settings.fast != FastRequest::Leave {
            params.insert(
                "fast".into(),
                json!(matches!(&settings.fast,FastRequest::Explicit(v) if v=="on")),
            );
        }
        let allowed = settings.mode.as_deref() == Some("bypassPermissions")
            && (self.config.authorize_full_access)(attempt);
        params.insert("allowDangerouslySkipPermissions".into(), json!(allowed));
        let mut table = locked(&self.table);
        let (_, effect) = match attempt {
            OpenAttempt::Create(attempt) => table.begin_create(
                false,
                attempt,
                OpenCreateRequest {
                    setup,
                    requested: settings,
                    stopped,
                },
            ),
            OpenAttempt::Restore(run) => table.begin_restore(
                None,
                self.address,
                RestoreOpening {
                    run,
                    session: HarnessSessionId(session),
                    via: if kind == "load" {
                        RestoreVia::Load
                    } else {
                        RestoreVia::Resume
                    },
                    setup,
                    requested_mode: settings.mode,
                },
                stopped,
            ),
        }
        .map_err(|e| e.reason)?;
        let taken = if let Effect::OfferCreate(start) = effect {
            start.offer.take()
        } else if let Effect::OfferRestore(start) = effect {
            start.offer.take()
        } else {
            false
        };
        if !taken {
            return Err(LifecycleRefusal::RouteUnavailable);
        }
        drop(table);
        self.step(attempt, Command::WriterAccepted)?;
        Ok(Opening {
            attempt,
            params: payload,
            load: kind == "load",
            allowed,
        })
    }
    async fn establish(
        &self,
        o: Opening,
        events: SessionLifecyclePort,
    ) -> Result<OpeningFact, OpeningFailure> {
        if o.params.get("permissionMode").and_then(Value::as_str) == Some("bypassPermissions")
            && !o.allowed
        {
            return Err(full_access_refused(
                "unapproved bypassPermissions during session open",
            ));
        }
        let mut client = ClaudeSdkClient::connect(&self.config.launch, self.config.clock.clone())
            .await
            .map_err(failure)?;
        let mut projection = Projection::default();
        let mut history = vec![];
        let mut opening_resets = Vec::new();
        let handle = o.params.get("sessionId").cloned();
        let writer = client.writer.clone();
        let request = writer.call(Method::Open, o.params);
        tokio::pin!(request);
        let data = loop {
            tokio::select! {
                biased;
                event = client.next_event() => {
                    let note = event.ok_or(OpeningFailure::Disconnected)?;
                    let mode = note.params.get("permissionMode").and_then(Value::as_str);
                    if note.method == Notice::Unauthorized || !o.allowed && mode == Some("bypassPermissions") {
                        return Err(full_access_refused("unapproved bypassPermissions during session open"));
                    }
                    if note.method == Notice::Ended {
                        let detail = note.params.get("error").and_then(Value::as_str).unwrap_or("session ended during opening");
                        warn_bridge("ended", detail);
                        return Err(OpeningFailure::Disconnected);
                    }
                    if note.method == Notice::Replay {
                        history.extend(projection.observe(&note));
                    }
                    if note.params.get("sessionId") == handle.as_ref()
                        && let Some(id) = note.reset_target()
                    {
                        opening_resets.push(id);
                    }
                }
                result = &mut request => break result.map_err(failure)?,
            }
        };
        let skills = reader::skills(&data);
        let settings: Settings =
            serde_json::from_value(data).map_err(|_| OpeningFailure::OutcomeUnknown)?;
        if settings.permission_mode == "bypassPermissions" && !o.allowed {
            return Err(full_access_refused(
                "unapproved bypassPermissions during session open",
            ));
        }
        let session = HarnessSessionId(settings.session_id.clone());
        let catalogue = settings.catalogue();
        let held = HeldSession {
            client,
            settings,
            opening_resets,
            projection,
            skills,
        };
        let step = |cmd| {
            self.step(o.attempt, cmd)
                .map_err(|_| OpeningFailure::Closed)
        };
        match o.attempt {
            OpenAttempt::Create(attempt) => {
                step(Command::Created(Box::new(held)))?;
                Ok(OpeningFact::Created { attempt, session })
            }
            OpenAttempt::Restore(run) => {
                let fast_on = (catalogue.fast_observed() == FastObserved::On)
                    .then(|| SettingApplication(Uuid::now_v7()));
                let readback = RestoreLoadReadback {
                    model: None,
                    effort: None,
                    fast_fallback_application: None,
                    catalogue: catalogue.into_record(),
                    router_auto_requested: held.settings.permission_mode == "auto",
                    mode: RestoredMode::Observed,
                    fast_on,
                };
                locked(&self.restorations).insert(run.generation, (session.0, writer.clone()));
                step(Command::RestoreProgress(
                    RestoreMilestone::held(held, None, None, o.load),
                    None,
                ))?;
                let opening = if o.load {
                    events
                        .send(SessionLifecycleFact::Replay { run, history })
                        .await
                        .map_err(|_| OpeningFailure::ReplayNotKnown)?;
                    step(Command::RestoreProgress(
                        RestoreMilestone::ReplayAdmitted,
                        None,
                    ))?;
                    RestoredOpening::Loaded {
                        readback,
                        accepted_mode_fallback: None,
                        replay: ReplayCompleteness::Complete,
                    }
                } else {
                    RestoredOpening::Resumed {
                        readback,
                        accepted_mode_fallback: None,
                    }
                };
                Ok(OpeningFact::Restored { run, opening })
            }
        }
    }
}
impl<C: Send + 'static> OwnerHarnessBinding<SessionHarnessPayloads<C>>
    for ClaudeSdkOwnerBinding<C>
{
    fn open(
        &mut self,
        request: OpenRequest,
        reply: LifecycleReply<OpeningFact>,
        events: SessionLifecyclePort,
        retired: RunRetirement,
    ) -> Result<(), LifecycleRefusal> {
        let opening = self.owner.prepare(request)?;
        let attempt = opening.attempt;
        let owner = self.owner.clone();
        self.owner.config.tasks.spawn(async move {
            let result = tokio::select! {
                biased;
                () = owner.stop.cancelled() => return,
                () = retired => Err(OpeningFailure::Closed),
                result = owner.establish(opening, events) => result,
            };
            let fact = result.unwrap_or_else(|failure| {
                if !matches!(
                    failure,
                    OpeningFailure::Refused(_) | OpeningFailure::ProviderError(_)
                ) {
                    warn_bridge("opening_failure", &format!("{failure:?}"));
                }
                let _ = owner.step(attempt, Command::OpenFailed);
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
                    OpenAttempt::Restore(run) => {
                        owner.retire(run.generation);
                        OpeningFact::RestoreFailed { run, failure }
                    }
                }
            });
            reply.send(fact);
        });
        Ok(())
    }
    fn configure_created(
        &self,
        attempt: CreateAttempt,
        reply: LifecycleReply<SessionCreatedSetupFact>,
        _: RunRetirement,
    ) -> Result<(), LifecycleRefusal> {
        let key = OpenAttempt::Create(attempt);
        let Effect::Configure { session, requested } = self
            .owner
            .step(key, Command::Configure(self.owner.stop.child_token()))?
        else {
            return Err(LifecycleRefusal::OpeningNotHeld);
        };
        let cat = session.settings.catalogue();
        let setup = report(&cat);
        let report = CreatedSetupReport {
            setup,
            effective_settings: cat.effective_settings(),
            catalogue: cat.into_record(),
            permission_mode: PermissionModeReport {
                requested: requested.mode.clone(),
                actual: Some(session.settings.permission_mode.clone()),
                reason: None,
            },
            router_auto_requested: requested.mode.as_deref() == Some("auto"),
            keep_fast_off: requested.fast == FastRequest::OffIfOffered,
            failed_setting: None,
        };
        self.owner.step(key, Command::Configured(session))?;
        reply.send(CreatedSetupFact::Configured {
            attempt,
            report: Box::new(report),
        });
        Ok(())
    }
    fn opening_is_held(&self, attempt: OpenAttempt) -> Held {
        if locked(&self.owner.table)
            .targeted(attempt)
            .is_some_and(OpeningRow::held)
        {
            Held::Held
        } else {
            Held::NotHeld(LifecycleRefusal::OpeningNotHeld)
        }
    }
    fn accept_settings(
        &self,
        attempt: OpenAttempt,
        accepted: &AcceptedRunSettings,
        _restore_notices: &[String],
    ) -> Result<SetupReport<CapabilityReport, SessionSettings>, LifecycleRefusal> {
        let Effect::Settings(report) = self.owner.step(
            attempt,
            Command::AcceptSettings(accepted.clone(), Vec::new()),
        )?
        else {
            return Err(LifecycleRefusal::OpeningNotHeld);
        };
        Ok(*report)
    }
    fn activate(
        &self,
        setup: ActivationSetup,
        _: AcceptedRunSettings,
        events: SessionLifecyclePort,
        retired: RunRetirement,
    ) -> Result<(), ActivationRefusal> {
        let owner = self.owner.clone();
        let mut table = locked(&owner.table);
        let (id, generation, effect) =
            table.begin_reader(false, owner.address, setup, &owner.stop)?;
        let Effect::StartReader(handoff) = effect else {
            return Err(ActivationRefusal::ReaderUnavailable);
        };
        let run = owner.run(generation);
        let mut state = locked(&owner.state);
        if state
            .ledger
            .open_run(run, handoff.session.settings.session_id.clone())
            != RunOpening::Opened
            || !state.ledger.activate_run(run)
        {
            return Err(ActivationRefusal::AlreadyActive);
        }
        table
            .apply(Slot::Run(generation), &id, Command::ReaderAccepted)
            .map_err(|e| ActivationRefusal::OpeningState(e.reason))?;
        let stop = handoff.run.stopped;
        let (completions, replies) = reply_carrier();
        state.routes.insert(
            run,
            Route {
                completions,
                writer: handoff.session.client.writer.clone(),
                settings: handoff.session.settings.clone(),
                scope: None,
                stop: stop.clone(),
                pending: BTreeMap::new(),
            },
        );
        drop(state);
        drop(table);
        locked(&owner.restorations).remove(&generation);
        self.owner.config.tasks.spawn(async move {
            let mut session = *handoff.session;
            tokio::select! {
                () = stop.cancelled() => {}
                () = retired => {}
                () = reader::observe(&owner,run,&mut session,&events,replies) => {}
            }
            owner.retire(generation);
            session.client.shutdown().await;
        });
        Ok(())
    }
    fn use_settings(&self, generation: SessionGeneration, accepted: AcceptedRunSettings) {
        if let Some(route) = locked(&self.owner.state)
            .routes
            .get_mut(&self.owner.run(generation))
        {
            let settings =
                ProviderSettingsCatalog::from_record(accepted.catalogue).effective_settings();
            if let Some(mode) = settings.mode {
                route.settings.permission_mode = mode;
            }
            if let Some(model) = settings.model {
                route.settings.model = model;
            }
            route.settings.effort = settings.effort;
            route.settings.fast_mode_state = match settings.fast {
                Some(FastObserved::On) => Some("on".into()),
                Some(FastObserved::Off) => Some("off".into()),
                _ => None,
            };
        }
    }
    fn note_provider_session_reset(
        &self,
        _generation: SessionGeneration,
        _new_session: HarnessSessionId,
    ) {
        // The bridge keeps the original handle for the entire query. The controller
        // persists the new transcript ID and supplies it on restore, fork and side questions.
    }
    fn retire(&self, generation: SessionGeneration) {
        self.owner.retire(generation)
    }
    fn set_scope(&self, change: TurnMembership) {
        locked(&self.owner.state)
            .ledger
            .apply_membership(self.owner.address.incarnation, change);
    }
    fn admit_again(&self, r: RunAttempt<CloseAttempt>) {
        locked(&self.owner.state)
            .ledger
            .readmit(self.owner.run(r.generation), r.attempt);
    }
    fn close(
        &self,
        attempt: RunAttempt<CloseAttempt>,
        reply: LifecycleReply<CloseFact>,
    ) -> Result<(), LifecycleRefusal> {
        let owner = self.owner.clone();
        let run = owner.run(attempt.generation);
        let mut state = locked(&owner.state);
        let route = state
            .routes
            .get(&run)
            .ok_or(LifecycleRefusal::RouteUnavailable)?;
        let writer = route.writer.clone();
        let session = route.settings.session_id.clone();
        let permit = writer.reserve().map_err(LifecycleRefusal::Writer)?;
        state
            .ledger
            .begin_close(run)
            .map_err(|_| LifecycleRefusal::RouteClosing)?
            .mark(attempt.attempt);
        let result = permit.send(Method::Close, json!({"sessionId":session}));
        drop(state);
        self.owner.config.tasks.spawn(async move {
            let fact = if matches!(result.await,Ok(Ok(v)) if v.get("closed").and_then(Value::as_bool)==Some(true)) {
                CloseFact::Closed { run: attempt }
            } else {
                CloseFact::Unknown {
                    run: attempt,
                    cause: CloseUncertainty::ReplyLost,
                }
            };
            reply.send(fact);
        });
        Ok(())
    }
    fn put_setting_back(
        &self,
        a: SettingAttempt,
        reserve: &mut dyn FnMut() -> ReplyAdmission<SettingFact>,
    ) -> Result<(), RestoreSettingRefusal> {
        let fail = RestoreSettingRefusal::Harness;
        let key = OpenAttempt::Restore(a.restore);
        let (session, writer) = locked(&self.owner.restorations)
            .get(&a.restore.generation)
            .cloned()
            .ok_or(fail(LifecycleRefusal::OpeningNotHeld))?;
        let Effect::ReserveSetter(claim) = self
            .owner
            .step(
                key,
                Command::PutSettingBack {
                    attempt: Box::new(a),
                    session: session.clone(),
                },
            )
            .map_err(fail)?
        else {
            return Err(fail(LifecycleRefusal::SettingValueNotOffered));
        };
        let ReplyAdmission::Reserved(reply) = reserve() else {
            let _ = self.owner.step(key, Command::SetterDone(claim));
            return Err(RestoreSettingRefusal::ReplyReservation);
        };
        let Effect::WriteSetter(write) = self
            .owner
            .step(key, Command::SetterReserved(claim.clone(), reply))
            .map_err(fail)?
        else {
            return Err(fail(LifecycleRefusal::OpeningNotHeld));
        };
        let SetterWrite {
            setting,
            restore,
            reply,
            plan,
            ..
        } = *write;
        if !claim.take() {
            reply.send(SettingFact::NotSent { restore, setting });
            return Ok(());
        }
        let owner = self.owner.clone();
        self.owner.config.tasks.spawn(async move {
            let result = writer
                .call(
                    Method::SetSetting,
                    json!({"sessionId":session,"kind":setting.kind.as_str(),"value":plan.value.0}),
                )
                .await;
            let observed = result
                .ok()
                .and_then(|v| v.get("value")?.as_str().map(|s| SettingValueId(s.into())));
            let _ = owner.step(key, Command::SetterDone(claim));
            let fact = if setting.kind == ProviderSettingKind::Mode {
                SettingFact::Mode {
                    restore,
                    setting,
                    outcome: observed.map_or(RestoreModeOutcome::Unconfirmed, |v| {
                        if v == plan.value {
                            RestoreModeOutcome::Confirmed(v)
                        } else {
                            RestoreModeOutcome::ReportedOther(v)
                        }
                    }),
                    catalogue: None,
                }
            } else {
                SettingFact::FastOff {
                    restore,
                    setting,
                    observation: SettingEvidence {
                        value: observed
                            .map_or(ObservedSetting::Unknown, ObservedSetting::Confirmed),
                        cause: None,
                    },
                    catalogue: None,
                }
            };
            reply.send(fact)
        });
        Ok(())
    }
}
