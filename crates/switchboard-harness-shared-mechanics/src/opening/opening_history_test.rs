//! Independent phase, slot and refusal expectations for interleaved opening histories.
use super::*;

struct ExpectedRow {
    attempt: OpenAttempt,
    instance: OpeningInstance,
    slot: Slot,
    phase: P,
}

impl ExpectedRow {
    fn check(&self, table: &Table) {
        use LifecycleRefusal as R;
        if self.phase == P::Terminal {
            assert!(table.get(self.slot).is_none());
            assert!(table.targeted(self.attempt).is_none());
            return;
        }
        let refusal = match self.phase {
            P::QueuedCreate
            | P::QueuedRestore
            | P::AwaitingCreate
            | P::AwaitingRestore
            | P::ConfiguringCreate
            | P::CapturingReplay
            | P::StartingReader => R::OpeningInProgress,
            P::HeldCreate => R::OpeningAlreadyHeld(HeldOpeningKind::Create),
            P::HeldRestore => R::OpeningAlreadyHeld(HeldOpeningKind::Restore),
            P::ConfiguredCreate | P::PreparedRestore => R::OpeningPrepared,
            P::Active => R::OpeningActive,
            P::ClosingLive | P::ClosingRestore | P::Readmitting | P::OfferingClose => {
                R::RouteClosing
            }
            P::CloseRefusedLive => R::CloseAlreadyRefused,
            P::RouteLost => R::BoundRouteUnavailable,
            other => panic!("unexpected model phase {other:?}"),
        };
        let row = table.exact(self.slot, &self.instance).expect("incumbent");
        assert_eq!((row.attempt(), row.phase()), (self.attempt, self.phase));
        assert_eq!(table.refusal_for(self.attempt, true), refusal);
        assert!(
            table
                .targeted(self.attempt)
                .unwrap()
                .instance()
                .is_same_as(&self.instance)
        );
        if let Slot::Run(run) = self.slot {
            assert!(
                table
                    .close_target(run, true)
                    .unwrap()
                    .is_same_as(&self.instance)
            );
            assert_eq!(table.close_target(run, false).err(), Some(refusal));
        }
    }

    fn step(&mut self, table: &mut Table, command: Input, event: E, next: P) -> Output {
        self.check(table);
        assert_eq!(
            OpeningPolicy::transition(&self.phase, event).unwrap().0,
            next
        );
        let effect = table
            .apply(self.slot, &self.instance, command)
            .unwrap_or_else(|err| panic!("{event:?} refused {:?}", err.reason));
        assert!(!effect.faulted());
        self.phase = next;
        self.check(table);
        effect
    }

    fn activate(&mut self, table: &mut Table, run: SessionGeneration) {
        let setup = match self.attempt {
            OpenAttempt::Create(attempt) => ActivationSetup::Created {
                attempt,
                generation: run,
            },
            OpenAttempt::Restore(attempt) => ActivationSetup::Restored(attempt),
        };
        assert_eq!(
            OpeningPolicy::transition(&self.phase, E::Activate)
                .unwrap()
                .0,
            P::StartingReader
        );
        let (instance, generation, effect) = table
            .begin_reader(true, owner(), setup, &CancellationToken::new())
            .unwrap();
        assert_eq!(generation, run);
        assert!(instance.is_same_as(&self.instance));
        assert!(matches!(effect, Effect::StartReader(_)));
        if let Slot::Create(_) = self.slot {
            assert!(table.get(self.slot).is_none());
        }
        self.slot = Slot::Run(run);
        self.phase = P::StartingReader;
        self.step(table, Command::ReaderAccepted, E::ReaderAccepted, P::Active);
    }
}

pub(super) fn run_history(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let mut table = Table::default();
    let first = generation(case);
    let second = SessionGeneration::from_number(if first == SessionGeneration::from_number(1) {
        2
    } else {
        1
    });
    let create = create_attempt(case.draw(gs::integers::<u16>().min_value(1).max_value(2)));
    let (instance, effect) = table
        .begin_create(false, create, create_request())
        .unwrap_or_else(|_| panic!("fresh create"));
    assert!(matches!(effect, Effect::OfferCreate(_)));
    let mut row = ExpectedRow {
        instance,
        slot: Slot::Create(create),
        attempt: OpenAttempt::Create(create),
        phase: P::QueuedCreate,
    };
    assert_eq!(
        refused(table.begin_create(
            false,
            create_attempt(if create == create_attempt(1) { 2 } else { 1 }),
            create_request()
        )),
        LifecycleRefusal::AttemptMismatch
    );
    row.check(&table);
    reach.mark("create_begin");
    let created = case.draw(gs::booleans());
    if created {
        row.step(
            &mut table,
            Command::WriterAccepted,
            E::WriterAccepted,
            P::AwaitingCreate,
        );
        reach.mark("create_writer_accepted");
        row.step(
            &mut table,
            Command::Created(Box::new(session())),
            E::ProviderCreated,
            P::HeldCreate,
        );
        reach.mark("create_provider_created");
        row.step(
            &mut table,
            Command::Configure(CancellationToken::new()),
            E::Configure,
            P::ConfiguringCreate,
        );
        row.step(
            &mut table,
            Command::Configured(Box::new(session())),
            E::Configured,
            P::ConfiguredCreate,
        );
        reach.mark("create_configure_and_configured");
        row.activate(&mut table, first);
        reach.mark("create_activate_rekey_to_run");
        reach.mark("create_reader_accepted_active");
        row.step(&mut table, Command::Retire, E::Retire, P::Terminal);
    } else {
        row.step(
            &mut table,
            Command::WriterRefused,
            E::WriterRefused,
            P::Terminal,
        );
        reach.mark("create_writer_refused");
    }
    let mut rows = Vec::new();
    for run in [first, second] {
        let bound = run == second || created;
        let load = case.draw(gs::booleans());
        let mut request = restore_request(run);
        if load {
            request.via = RestoreVia::Load;
        }
        let attempt = OpenAttempt::Restore(request.run);
        let (instance, effect) = table
            .begin_restore(
                bound.then_some("bound-session"),
                owner(),
                request,
                CancellationToken::new(),
            )
            .unwrap_or_else(|_| panic!("restore"));
        let Effect::OfferRestore(start) = effect else {
            panic!("restore offer")
        };
        let mut restore = ExpectedRow {
            instance,
            attempt,
            phase: P::QueuedRestore,
            slot: Slot::Run(run),
        };
        restore.check(&table);
        reach.mark(if bound {
            "restore_begin_bound"
        } else {
            "restore_begin_unbound"
        });
        assert_eq!(
            refused(table.begin_restore(
                Some("other"),
                owner(),
                restore_request(run),
                CancellationToken::new()
            )),
            LifecycleRefusal::AttemptMismatch
        );
        restore.check(&table);
        assert_eq!(
            refused(table.apply(restore.slot, &restore.instance, Command::ReaderAccepted)),
            LifecycleRefusal::OpeningInProgress
        );
        restore.check(&table);
        reach.mark("restore_wrong_session_refused");
        restore.step(
            &mut table,
            Command::WriterAccepted,
            E::WriterAccepted,
            P::AwaitingRestore,
        );
        rows.push((restore, start.resources.route, run, load));
    }
    // Advance either generation without disturbing its neighbour.
    while !rows.is_empty() {
        let index = case.draw(gs::integers::<usize>().max_value(rows.len() - 1));
        let (row, route, run, load) = &mut rows[index];
        let close = RunAttempt {
            generation: *run,
            attempt: CloseAttempt(create_attempt(12).0),
        };
        match row.phase {
            P::AwaitingRestore if case.draw(gs::booleans()) => {
                row.step(
                    &mut table,
                    Command::CloseAsked(close),
                    E::CloseAsked,
                    P::OfferingClose,
                );
                reach.mark("close_asked_from_restore");
                let signal = TestRestoreSignal::ordered(
                    tokio::sync::oneshot::channel().0,
                    OrderWitness::default(),
                );
                let progress = RestoreMilestone::held(session(), None, None, *load);
                assert!(matches!(
                    row.step(
                        &mut table,
                        Command::RestoreProgress(progress, Some(signal)),
                        E::DeferRestore,
                        P::OfferingClose
                    ),
                    Effect::Deferred
                ));
                reach.mark("close_deferred_restore");
                row.step(
                    &mut table,
                    Command::CloseOffered(close, true),
                    E::CloseAcceptedRestore,
                    P::ClosingRestore,
                );
                row.step(
                    &mut table,
                    Command::CloseSettled(CloseFact::Closed { run: close }),
                    E::CloseConfirmed,
                    P::Terminal,
                );
                reach.mark("close_confirmed");
            }
            P::AwaitingRestore => {
                let progress = Command::RestoreProgress(
                    RestoreMilestone::held(session(), None, None, *load),
                    None,
                );
                if *load {
                    row.step(
                        &mut table,
                        progress,
                        E::RestoreLoadReply,
                        P::CapturingReplay,
                    );
                    row.step(
                        &mut table,
                        Command::RestoreProgress(RestoreMilestone::ReplayAdmitted, None),
                        E::ReplayAdmitted,
                        P::HeldRestore,
                    );
                    reach.mark("restore_load_replay_held");
                } else {
                    row.step(&mut table, progress, E::RestoreResumeReply, P::HeldRestore);
                    reach.mark("restore_resume_held");
                }
            }
            P::HeldRestore => {
                if case.draw(gs::booleans()) {
                    assert!(matches!(
                        row.step(&mut table, setter(*run), E::PutSettingBack, P::HeldRestore),
                        Effect::ReserveSetter(_)
                    ));
                }
                row.step(
                    &mut table,
                    Command::AcceptSettings(
                        AcceptedRunSettings {
                            catalogue: Default::default(),
                            router_auto_requested: case.draw(gs::booleans()),
                        },
                        Vec::new(),
                    ),
                    E::AcceptSettings,
                    P::PreparedRestore,
                );
                reach.mark("restore_accept_settings_prepared");
            }
            P::PreparedRestore => {
                row.activate(&mut table, *run);
                reach.mark("restore_activate_active");
            }
            P::Active if case.draw(gs::integers::<u8>().max_value(5)) == 5 => {
                route.mark_removed();
                row.step(
                    &mut table,
                    Command::RouteRemoved(route.clone()),
                    E::RouteRemoved,
                    P::RouteLost,
                );
                row.step(&mut table, Command::Retire, E::Retire, P::Terminal);
            }
            P::Active => {
                row.step(
                    &mut table,
                    Command::CloseAsked(close),
                    E::CloseAsked,
                    P::OfferingClose,
                );
                reach.mark("close_asked_from_active");
                row.step(
                    &mut table,
                    Command::CloseOffered(close, true),
                    E::CloseAcceptedLive,
                    P::ClosingLive,
                );
            }
            P::ClosingLive => {
                row.step(
                    &mut table,
                    Command::CloseSettled(CloseFact::RefusedStillLive { run: close }),
                    E::CloseRefused,
                    P::CloseRefusedLive,
                );
                reach.mark("close_refused_live");
                row.step(
                    &mut table,
                    Command::AdmitAgain(close.attempt),
                    E::AdmitAgain,
                    P::Readmitting,
                );
                let (outcome, event, next, label) =
                    match case.draw(gs::integers::<u8>().max_value(4)) {
                        0 => (
                            ReadmitOutcome::Reopened,
                            E::Readmitted,
                            P::Active,
                            "readmit_reopened",
                        ),
                        1 => (
                            ReadmitOutcome::MarkerAbsent,
                            E::Readmitted,
                            P::Active,
                            "readmit_marker_absent_live",
                        ),
                        2 => {
                            route.mark_removed();
                            (
                                ReadmitOutcome::MarkerAbsent,
                                E::RouteRemoved,
                                P::RouteLost,
                                "readmit_marker_absent_route_removed",
                            )
                        }
                        3 => (
                            ReadmitOutcome::DifferentMarker,
                            E::ReadmitFailed,
                            P::RouteLost,
                            "readmit_different_marker",
                        ),
                        _ => (
                            ReadmitOutcome::RouteLost,
                            E::RouteRemoved,
                            P::RouteLost,
                            "readmit_route_lost",
                        ),
                    };
                row.step(
                    &mut table,
                    Command::ReadmitResult(close.attempt, outcome),
                    event,
                    next,
                );
                reach.mark(label);
                row.step(&mut table, Command::Retire, E::Retire, P::Terminal);
            }
            other => panic!("unexpected restore stage {other:?}"),
        }
        if row.phase == P::Terminal {
            rows.swap_remove(index);
        }
        for (other, ..) in &rows {
            other.check(&table);
        }
    }
}
