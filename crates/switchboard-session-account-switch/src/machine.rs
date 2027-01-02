//! The next durable phase is saved before its effect is dispatched.
use crate::journal::MoveJournal;
use serde::{Deserialize, Serialize};
use switchboard_session_payloads::session_account::{
    AccountSwitchPhase as Phase, AccountSwitchRefusalCode as Code, AccountSwitchTiming as Timing,
    AccountSwitchWarning, SessionAccountSwitchOutcome as Outcome,
};
use workspace_ids::RequestId;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Route {
    Proxy { from: Option<String> },
    Antigravity { from: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchRequest {
    pub request_id: RequestId,
    pub switch_id: RequestId,
    pub route: Route,
    pub to: String,
    pub to_label: String,
    pub warnings: Vec<AccountSwitchWarning>,
    pub timing: Timing,
}

impl SwitchRequest {
    fn switched(&self) -> Outcome {
        Outcome::Switched {
            switch_id: self.switch_id.to_string(),
            from_profile_id: match &self.route {
                Route::Proxy { from } => from.clone(),
                Route::Antigravity { from } => Some(from.clone()),
            },
            to_profile_id: self.to.clone(),
            to_label: self.to_label.clone(),
            warnings: self.warnings.clone(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Migration {
    pub request: SwitchRequest,
    pub backup_dir: String,
    pub journal: MoveJournal,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Rollback {
    pub migration: Migration,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_reason: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", content = "operation", deny_unknown_fields)]
pub enum SwitchState {
    #[default]
    Idle,
    PendingAtTurnEnd(SwitchRequest),
    RebindingAffinity(SwitchRequest),
    QuiescingSource(SwitchRequest),
    PreflightCollisionCheck(SwitchRequest),
    BackingUp(SwitchRequest),
    Moving(Migration),
    PinUpdating(Migration),
    OpeningTarget(Migration),
    QuiescingTargetForRollback(Rollback),
    RollingBack(Rollback),
    RollbackPending {
        rollback: Rollback,
        last_error: String,
    },
}

impl SwitchState {
    pub fn active(&self) -> Option<(&SwitchRequest, Phase)> {
        Some(match self {
            Self::Idle => return None,
            Self::PendingAtTurnEnd(r) => (r, Phase::PendingAtTurnEnd),
            Self::RebindingAffinity(r) => (r, Phase::RebindingAffinity),
            Self::QuiescingSource(r) => (r, Phase::QuiescingSource),
            Self::PreflightCollisionCheck(r) => (r, Phase::PreflightCollisionCheck),
            Self::BackingUp(r) => (r, Phase::BackingUp),
            Self::Moving(m) => (&m.request, Phase::Moving),
            Self::PinUpdating(m) => (&m.request, Phase::PinUpdating),
            Self::OpeningTarget(m) => (&m.request, Phase::OpeningTarget),
            Self::QuiescingTargetForRollback(r) => {
                (&r.migration.request, Phase::QuiescingTargetForRollback)
            }
            Self::RollingBack(r) => (&r.migration.request, Phase::RollingBack),
            Self::RollbackPending { rollback, .. } => {
                (&rollback.migration.request, Phase::RollbackPending)
            }
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TurnActivity {
    Idle,
    Active,
    Stalled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SwitchEvent {
    SwitchRequested {
        request: SwitchRequest,
        turn: TurnActivity,
        driver_authorized: bool,
    },
    TurnEnded {
        driver_still_authorized: bool,
    },
    TurnStalledWhilePending,
    RouterRestarted,
    AffinityRebound,
    AffinityRebindFailed(Code),
    SourceQuiesced,
    SourceQuiesceTimedOut,
    PreflightChecked(Result<(), Code>),
    BackupFinished(Result<(String, MoveJournal), Code>),
    FilesMoved(MoveJournal),
    MoveFailed {
        reason: String,
        partial_journal: MoveJournal,
    },
    PinAndPoolCommitted,
    PinCommitFailed(String),
    TargetLoaded,
    TargetLoadFailed(String),
    TargetQuiesced,
    TargetQuiesceTimedOut,
    RollbackFinished,
    RollbackIoFailed(String),
    RollbackRetryTriggered,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SwitchEffect {
    PersistSwitchState,
    AtomicCommitReceiptAndClearSwitch(RequestId, Outcome),
    SaveReceipt(RequestId, Outcome),
    Reply(Outcome),
    EmitAccountStateEvent,
    AppendTimelineNotice,
    ReleaseHeldPromptsAndRescanWakes,
    InspectProxyPinForRestartRecovery,
    RebindProxyAffinity,
    CancelAndCloseSourceChat,
    RunPreflightCollisionAndPathCheck,
    CreateAndVerifySha512Backup,
    ExecuteJournaledSingleChatMove,
    CommitPinAndPoolRebind,
    EvictSourceAndOpenTarget,
    CloseAndPollTargetDbHolders,
    ExecuteJournaledRollback,
    ScheduleRollbackRetry,
}

use SwitchEffect as Effect;
use SwitchEvent as Event;
use SwitchState as State;
type Transition = (State, Vec<Effect>);

fn advance(state: State, effect: Effect) -> Transition {
    (
        state,
        vec![
            Effect::PersistSwitchState,
            Effect::EmitAccountStateEvent,
            effect,
        ],
    )
}

fn finish(request: &SwitchRequest, outcome: Outcome) -> Transition {
    (
        State::Idle,
        vec![
            Effect::AtomicCommitReceiptAndClearSwitch(request.request_id.clone(), outcome),
            Effect::EmitAccountStateEvent,
            Effect::AppendTimelineNotice,
            Effect::ReleaseHeldPromptsAndRescanWakes,
        ],
    )
}

fn refuse(request: &SwitchRequest, code: Code) -> Transition {
    finish(request, Outcome::Refused { code })
}

fn begin(request: SwitchRequest) -> Transition {
    match request.route {
        Route::Proxy { .. } => advance(
            State::RebindingAffinity(request),
            Effect::RebindProxyAffinity,
        ),
        Route::Antigravity { .. } => advance(
            State::QuiescingSource(request),
            Effect::CancelAndCloseSourceChat,
        ),
    }
}

fn rollback(migration: Migration, reason: String) -> Transition {
    advance(
        State::QuiescingTargetForRollback(Rollback {
            migration,
            reason,
            pending_reason: None,
        }),
        Effect::CloseAndPollTargetDbHolders,
    )
}

fn blocked(rollback: Rollback, last_error: String) -> Transition {
    advance(
        State::RollbackPending {
            rollback,
            last_error,
        },
        Effect::ScheduleRollbackRetry,
    )
}

fn admit(state: State, request: SwitchRequest, turn: TurnActivity, authorized: bool) -> Transition {
    if !authorized {
        return (
            state,
            vec![Effect::Reply(Outcome::Refused {
                code: Code::PermissionDenied,
            })],
        );
    }
    if let Some((current, phase)) = state.active() {
        if current.request_id == request.request_id {
            if current.to != request.to || current.timing != request.timing {
                return (
                    state,
                    vec![Effect::Reply(Outcome::Refused {
                        code: Code::RequestIdConflict,
                    })],
                );
            }
            if let State::RollbackPending {
                mut rollback,
                last_error,
            } = state
            {
                rollback.pending_reason = Some(last_error);
                return advance(
                    State::QuiescingTargetForRollback(rollback),
                    Effect::CloseAndPollTargetDbHolders,
                );
            }
            let reply = Outcome::Accepted {
                switch_id: current.switch_id.to_string(),
                phase,
                warnings: current.warnings.clone(),
            };
            return (state, vec![Effect::Reply(reply)]);
        }
        if phase == Phase::PendingAtTurnEnd && request.timing == Timing::CancelActiveTurnAndContinue
        {
            let (next, mut actions) = begin(request);
            actions.insert(
                0,
                Effect::SaveReceipt(
                    current.request_id.clone(),
                    Outcome::Refused {
                        code: Code::SupersededByNewSwitch,
                    },
                ),
            );
            actions.insert(1, Effect::EmitAccountStateEvent);
            return (next, actions);
        }
        let code = if phase == Phase::RollbackPending {
            Code::RollbackPending
        } else {
            Code::SwitchAlreadyInProgress
        };
        return (
            state,
            vec![Effect::SaveReceipt(
                request.request_id,
                Outcome::Refused { code },
            )],
        );
    }
    match (turn, request.timing) {
        (TurnActivity::Stalled, Timing::AtTurnEnd) => (
            State::Idle,
            vec![
                Effect::SaveReceipt(
                    request.request_id,
                    Outcome::Refused {
                        code: Code::TurnStalledUseCancelAndContinue,
                    },
                ),
                Effect::EmitAccountStateEvent,
            ],
        ),
        (TurnActivity::Active, Timing::AtTurnEnd) => (
            State::PendingAtTurnEnd(request),
            vec![Effect::PersistSwitchState, Effect::EmitAccountStateEvent],
        ),
        _ => begin(request),
    }
}

pub struct ManualAccountSwitchMachine;

impl ManualAccountSwitchMachine {
    #[must_use]
    pub fn transition(state: State, event: Event) -> Transition {
        match (state, event) {
            (
                s,
                Event::SwitchRequested {
                    request,
                    turn,
                    driver_authorized,
                },
            ) => admit(s, request, turn, driver_authorized),
            (
                State::PendingAtTurnEnd(r),
                Event::TurnEnded {
                    driver_still_authorized: true,
                },
            ) => begin(r),
            (
                State::PendingAtTurnEnd(r),
                Event::TurnEnded {
                    driver_still_authorized: false,
                },
            ) => refuse(&r, Code::PermissionDenied),
            (State::PendingAtTurnEnd(r), Event::TurnStalledWhilePending) => {
                refuse(&r, Code::TurnStalledUseCancelAndContinue)
            }
            (
                State::PendingAtTurnEnd(r)
                | State::QuiescingSource(r)
                | State::PreflightCollisionCheck(r)
                | State::BackingUp(r),
                Event::RouterRestarted,
            ) => refuse(&r, Code::InterruptedByRestart),
            (s @ State::RebindingAffinity(_), Event::RouterRestarted) => {
                (s, vec![Effect::InspectProxyPinForRestartRecovery])
            }
            (State::RebindingAffinity(r), Event::AffinityRebound) => finish(&r, r.switched()),
            (State::RebindingAffinity(r), Event::AffinityRebindFailed(code)) => refuse(&r, code),
            (State::QuiescingSource(r), Event::SourceQuiesceTimedOut) => finish(
                &r,
                Outcome::WaitingForLock {
                    switch_id: r.switch_id.to_string(),
                    reason: "The original chat database is still open. Try again when it closes."
                        .into(),
                },
            ),
            (State::QuiescingSource(r), Event::SourceQuiesced) => advance(
                State::PreflightCollisionCheck(r),
                Effect::RunPreflightCollisionAndPathCheck,
            ),
            (State::PreflightCollisionCheck(r), Event::PreflightChecked(Err(code)))
            | (State::BackingUp(r), Event::BackupFinished(Err(code))) => refuse(&r, code),
            (State::PreflightCollisionCheck(r), Event::PreflightChecked(Ok(()))) => {
                advance(State::BackingUp(r), Effect::CreateAndVerifySha512Backup)
            }
            (State::BackingUp(request), Event::BackupFinished(Ok((backup_dir, journal)))) => {
                advance(
                    State::Moving(Migration {
                        request,
                        backup_dir,
                        journal,
                    }),
                    Effect::ExecuteJournaledSingleChatMove,
                )
            }
            (State::Moving(mut m), Event::FilesMoved(journal)) => {
                m.journal = journal;
                advance(State::PinUpdating(m), Effect::CommitPinAndPoolRebind)
            }
            (
                State::Moving(mut m),
                Event::MoveFailed {
                    reason,
                    partial_journal,
                },
            ) => {
                m.journal = partial_journal;
                rollback(m, reason)
            }
            (State::PinUpdating(m), Event::PinAndPoolCommitted) => {
                advance(State::OpeningTarget(m), Effect::EvictSourceAndOpenTarget)
            }
            (State::PinUpdating(m), Event::PinCommitFailed(reason))
            | (State::OpeningTarget(m), Event::TargetLoadFailed(reason)) => rollback(m, reason),
            (State::OpeningTarget(m), Event::TargetLoaded) => {
                finish(&m.request, m.request.switched())
            }
            (
                State::Moving(m) | State::PinUpdating(m) | State::OpeningTarget(m),
                Event::RouterRestarted,
            ) => rollback(m, "Router restarted during the move.".into()),
            (State::QuiescingTargetForRollback(r), Event::TargetQuiesced) => {
                advance(State::RollingBack(r), Effect::ExecuteJournaledRollback)
            }
            (State::QuiescingTargetForRollback(r), Event::TargetQuiesceTimedOut) => blocked(
                r,
                "The destination chat database is still open. Restoration will retry.".into(),
            ),
            (State::RollingBack(r), Event::RollbackIoFailed(error)) => blocked(r, error),
            (
                State::RollbackPending {
                    rollback: mut r,
                    last_error,
                },
                Event::RollbackRetryTriggered | Event::RouterRestarted,
            ) => {
                r.pending_reason = Some(last_error);
                advance(
                    State::QuiescingTargetForRollback(r),
                    Effect::CloseAndPollTargetDbHolders,
                )
            }
            (
                State::RollingBack(r) | State::QuiescingTargetForRollback(r),
                Event::RouterRestarted,
            ) => advance(
                State::QuiescingTargetForRollback(r),
                Effect::CloseAndPollTargetDbHolders,
            ),
            (State::RollingBack(r), Event::RollbackFinished) => {
                let request = &r.migration.request;
                let Route::Antigravity { from } = &request.route else {
                    return blocked(
                        r,
                        "The original profile is missing. Restoration will retry.".into(),
                    );
                };
                finish(
                    request,
                    Outcome::RolledBack {
                        switch_id: request.switch_id.to_string(),
                        restored_profile_id: from.clone(),
                        reason: r.reason,
                    },
                )
            }
            (s, _) => (s, vec![]),
        }
    }
}

#[cfg(test)]
#[path = "machine_test.rs"]
mod machine_test;
