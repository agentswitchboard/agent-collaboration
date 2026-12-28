//! The stored decision is sampled at setup, even if a reopen arrives before its reply.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) enum SavedSetup {
    Open,
    Closed,
    Archived,
    SettlementPending,
}

impl SavedSetup {
    fn blocked_read(self, run: RunAttempt<LoadAttempt>) -> Option<SessionStoreResult> {
        match self {
            Self::Open => None,
            Self::Closed | Self::Archived => Some(SessionStoreResult::RestoreSetupClosed(run)),
            Self::SettlementPending => Some(SessionStoreResult::RestoreSetup {
                run,
                outcome: EffectOutcome::Failed,
            }),
        }
    }
}

impl Mailbox {
    pub(super) fn observe_store(&mut self, request: SessionStoreRequest) {
        if let SessionStoreRequest::ReadRestoreSetup(run) = &request
            && let Some(result) = self.saved.blocked_read(*run)
        {
            self.arrivals.push(OwnerEvent::Store(result));
            return;
        }
        for outcome in [
            EffectOutcome::Applied,
            EffectOutcome::Failed,
            EffectOutcome::Unknown,
        ] {
            let event = match &request {
                SessionStoreRequest::RecordTerminal { write, .. } => SessionStoreResult::Terminal {
                    write: *write,
                    outcome,
                },
                SessionStoreRequest::ReadRestoreSetup(run) => {
                    SessionStoreResult::RestoreSetup { run: *run, outcome }
                }
                SessionStoreRequest::MarkDispatch(TurnDispatchMark { input, .. })
                | SessionStoreRequest::MarkQueuedDispatch(input) => SessionStoreResult::Dispatch {
                    input: input.clone(),
                    outcome,
                },
                SessionStoreRequest::UndoDispatch(input) => SessionStoreResult::UndoDispatch {
                    input: input.clone(),
                    outcome,
                },
                SessionStoreRequest::ReconcileLateCancelledPrompt(input) => {
                    SessionStoreResult::LateCancelledPromptReconciled {
                        input: input.clone(),
                        outcome,
                    }
                }
                SessionStoreRequest::MarkSteerDispatch(input) => {
                    SessionStoreResult::SteerDispatch {
                        input: input.clone(),
                        outcome,
                    }
                }
                SessionStoreRequest::RecordConfirmedSetting { setting, .. } => {
                    SessionStoreResult::ConfirmedSetting {
                        setting: *setting,
                        outcome,
                    }
                }
            };
            self.arrivals.push(OwnerEvent::Store(event));
        }
    }
}

pub(super) fn check_result(event: &OwnerEvent, owner: &SessionOwnerState, effects: &[OwnerEffect]) {
    let (run, expected) = match event {
        OwnerEvent::Store(SessionStoreResult::RestoreSetupClosed(run)) => {
            (run, RestoreFailure::Closed)
        }
        OwnerEvent::Store(SessionStoreResult::RestoreSetup {
            run,
            outcome: EffectOutcome::Failed | EffectOutcome::Unknown,
        }) => (
            run,
            RestoreFailure::LocalPrerequisite {
                stage: PreparationStage::SavedSetup,
            },
        ),
        _ => return,
    };
    assert!(!effects.iter().any(|effect| matches!(
        effect,
        OwnerEffect::Wire(SessionWireRequest::Restore { .. })
    )));
    let result = owner.snapshot().last_restore.expect("retired setup");
    assert_eq!(result.attempt, *run);
    assert_eq!(result.phase, RestorePhase::Preflight);
    assert_eq!(
        result.disposition,
        RestoreDisposition::Retired {
            failure: expected,
            remote: RemoteEffect::None
        }
    );
}

#[test]
fn saved_close_archive_and_pending_retire_the_attempt_before_wire_and_allow_a_later_open() {
    for saved in [
        SavedSetup::Closed,
        SavedSetup::Archived,
        SavedSetup::SettlementPending,
    ] {
        let mut mailbox = Mailbox::new();
        mailbox.saved = saved;
        mailbox.deliver(OwnerEvent::Command(SessionOwnerCommand::Restore {
            attempt: LoadAttempt(uuid(11)),
            via: RestoreVia::Load,
        }));
        let answer = mailbox
            .arrivals
            .iter()
            .find(|event| matches!(event, OwnerEvent::Store(_)))
            .cloned()
            .expect("setup result");
        mailbox.deliver(answer);
        assert!(matches!(
            mailbox.owner.snapshot().lifecycle,
            SessionLifecycle::NotLoaded { .. }
        ));
        if matches!(saved, SavedSetup::Closed) {
            mailbox.saved = SavedSetup::Open;
            let next = LoadAttempt(uuid(12));
            mailbox.deliver(OwnerEvent::Command(SessionOwnerCommand::Restore {
                attempt: next,
                via: RestoreVia::Load,
            }));
            let setup = mailbox
                .arrivals
                .iter()
                .find(|event| {
                    matches!(event,
                        OwnerEvent::Store(SessionStoreResult::RestoreSetup {
                            run, outcome: EffectOutcome::Applied,
                        }) if run.attempt == next
                    )
                })
                .cloned()
                .expect("a reopened session can read setup");
            mailbox.deliver(setup);
            assert!(mailbox.arrivals.iter().any(|event| matches!(event,
                OwnerEvent::Wire(SessionWireResult::Restore {run, ..}) if run.attempt == next
            )));
        }
    }
}

pub(super) fn settle_during_restore(
    case: &hegel::TestCase,
    mut mailbox: Mailbox,
    run: RunAttempt<LoadAttempt>,
) {
    let phase = case.draw(gs::integers::<u8>().max_value(2));
    let setup = OwnerEvent::Store(SessionStoreResult::RestoreSetup {
        run,
        outcome: EffectOutcome::Applied,
    });
    if phase >= 1 {
        mailbox.deliver(setup.clone());
    }
    if phase == 2 {
        mailbox.deliver(restore_reply(run));
    }
    let remote = match phase {
        0 => RemoteEffect::None,
        1 => RemoteEffect::Unknown,
        _ => RemoteEffect::Applied,
    };
    assert!(
        matches!(mailbox.owner.snapshot().lifecycle, SessionLifecycle::Loading {generation, ..} if generation == run.generation)
    );
    mailbox.saved = SavedSetup::Archived;
    mailbox.deliver(OwnerEvent::SessionSettled(run.generation));
    let snapshot = mailbox.owner.snapshot();
    assert_eq!(
        snapshot.lifecycle,
        SessionLifecycle::NotLoaded {
            last: run.generation
        }
    );
    let result = snapshot.last_restore.expect("settled while loading");
    assert_eq!(result.attempt, run);
    assert_eq!(result.phase, RestorePhase::Attempted);
    assert_eq!(
        result.disposition,
        RestoreDisposition::Retired {
            failure: RestoreFailure::Closed,
            remote
        }
    );
    assert_late(&mailbox.owner, setup);
    assert_late(&mailbox.owner, restore_reply(run));
    assert_late(&mailbox.owner, activated(run, Ok(())));
}

#[test]
fn settlement_retires_the_loading_generation_and_closes_its_waiting_inputs() {
    let mut owner = fresh();
    let run = open_wire(&mut owner, 1);
    let waiting = input(run.generation, 2);
    enqueue_prompt(&mut owner, &waiting);
    assert_late(&owner, OwnerEvent::RunLost(run.generation));
    assert_late(
        &owner,
        OwnerEvent::SessionSettled(SessionGeneration::UNTRACKED),
    );
    let effects = apply(&mut owner, OwnerEvent::SessionSettled(run.generation));
    assert!(effects.contains(&OwnerEffect::RetireRoute(
        run.generation,
        RouteRetirement::RestoreFailed
    )));
    assert!(
        effects.contains(&OwnerEffect::Reply(SessionOwnerReply::InputUnsent {
            input: waiting,
            reason: RevokeReason::QueueClosed,
        }))
    );
    assert_late(&owner, restore_reply(run));
    assert_late(&owner, OwnerEvent::SessionSettled(run.generation));
    assert_eq!(
        owner.snapshot().lifecycle,
        SessionLifecycle::NotLoaded {
            last: run.generation
        }
    );
}

#[test]
fn settlement_of_a_live_run_matches_run_loss_and_ignores_closing_or_replacement_runs() {
    let mut owner = fresh();
    let live = restore_live(&mut owner, 1);
    let mut lost = owner.clone();
    let settled = OwnerEvent::SessionSettled(live.generation);
    let mut closing = owner.clone();
    start_close(&mut closing, live.generation, 2);
    assert!(matches!(
        closing.snapshot().lifecycle,
        SessionLifecycle::Closing { .. }
    ));
    assert_late(&closing, settled.clone());
    assert_eq!(
        apply(&mut owner, settled.clone()),
        apply(&mut lost, OwnerEvent::RunLost(live.generation))
    );
    assert_eq!(owner, lost);
    let replacement = restore_live(&mut owner, 3);
    assert_ne!(replacement.generation, live.generation);
    assert_late(&owner, settled);
}
