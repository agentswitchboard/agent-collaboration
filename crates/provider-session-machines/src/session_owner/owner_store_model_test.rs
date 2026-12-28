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
