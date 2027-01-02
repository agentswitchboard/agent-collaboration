//! The step vocabulary a workerd case sends, mapped onto core's storage conformance
//! statements, so the SQL lives in core and the cases only compose it.

use central_storage::{
    AlarmUpdate, RowExpectation, SafeInteger, SqlValue, Statement, StatementBatch,
};
use collaboration_central_core::storage_conformance as conformance;
use fleet_runtime::PausePoint;
use serde::{Deserialize, Serialize};
use sqlx_core::migrate::Migrator;

/// Which test-only migration source the case object opens with.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum CaseMigrator {
    Widgets,
    FailingSecondStatement,
    Sessions,
    BeforeWarmPings,
}

impl CaseMigrator {
    pub(crate) fn migrator(self) -> Migrator {
        match self {
            Self::Widgets => conformance::widgets_migrator(),
            Self::FailingSecondStatement => conformance::failing_second_statement_migrator(),
            Self::BeforeWarmPings => Migrator::with_migrations(
                fleet_storage_schema::workspace_migrations::central_migrator()
                    .iter()
                    .filter(|m| m.version <= 44)
                    .cloned()
                    .collect(),
            ),
            Self::Sessions => fleet_storage_schema::workspace_migrations::central_migrator(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum CaseStep {
    #[serde(rename_all = "camelCase")]
    InsertOwner { owner_id: String },
    #[serde(rename_all = "camelCase")]
    InsertWidget {
        widget_id: String,
        owner_id: String,
        name: SqlValue,
        active: SqlValue,
        /// Refused at decoding when outside ±(2^53−1).
        due_at_ms: Option<SafeInteger>,
    },
    #[serde(rename_all = "camelCase")]
    RetireLiveWidget { widget_id: String },
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum CaseAlarm {
    Unchanged,
    EarliestWidgetDue,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CaseBatch {
    pub(crate) steps: Vec<CaseStep>,
    pub(crate) alarm: CaseAlarm,
}

impl CaseBatch {
    pub(crate) fn into_batch(self) -> StatementBatch {
        StatementBatch {
            statements: self
                .steps
                .into_iter()
                .map(|step| match step {
                    CaseStep::InsertOwner { owner_id } => {
                        conformance::insert_owner(&owner_id, RowExpectation::Exactly(1))
                    }
                    CaseStep::InsertWidget {
                        widget_id,
                        owner_id,
                        name,
                        active,
                        due_at_ms,
                    } => conformance::insert_widget(&widget_id, &owner_id, name, active, due_at_ms),
                    CaseStep::RetireLiveWidget { widget_id } => {
                        conformance::retire_live_widget(&widget_id)
                    }
                })
                .collect(),
            alarm: match self.alarm {
                CaseAlarm::Unchanged => AlarmUpdate::Unchanged,
                CaseAlarm::EarliestWidgetDue => conformance::alarm_from_earliest_widget_due(),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum CaseRead {
    ListWidgets,
    CountOwners,
    ListTables,
    ListAppliedMigrations,
}

impl CaseRead {
    pub(crate) fn statement(self) -> Statement {
        match self {
            Self::ListWidgets => conformance::list_widgets(),
            Self::CountOwners => conformance::count_owners(),
            Self::ListTables => conformance::list_tables(),
            Self::ListAppliedMigrations => conformance::list_applied_migrations(),
        }
    }
}

/// A store call a case sends to a workspace store.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum CaseStoreCall {
    Batch(CaseBatch),
    Read(CaseRead),
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum CasePausePoint {
    AfterReads,
    AfterStoreApplied,
    BeforeStoreCommit,
    BeforeWorkspaceRequestApplying,
    BeforeCentralMailApplying,
    AfterWorkspaceExecute,
    EngineCompletionEntered,
    BeforeDueContinuation,
    BeforeDeferredDueWork,
    BeforeLinkReplyWrite,
    BeforePrivateReplySinkReads,
    BeforeHeaderOnlyReplyTurn,
    BeforeDueAlarmPublication,
    AfterNoticesCommitted,
    BeforeDrainCommit,
    AfterDrainCommit,
    BeforeTimerCommit,
    BeforeWakeRequestCommit,
    BeforeReceiptTransaction,
    BeforeMachineLinkWelcome,
    AfterMachineLinkWelcome,
    BeforeSessionTransaction,
    AfterCentralCallDispatch,
    BeforeApprovalCommit,
    ApprovalEndingNeverReached,
    ApprovalEndingAnswerApplied,
    BeforeApprovalEndingWrite,
    BeforeApprovalEndingEnqueue,
    BeforeApprovalCarrierTurn,
    BeforeParentApprovalTransaction,
    BeforeParentApprovalReply,
    BeforeSessionReattachReply,
    BeforeApprovalNoticeWrite,
    BeforeScheduleStartWrite,
    AfterApprovalNoticeAttempt,
    AfterApprovalNoticeRecovery,
    BeforeMacEndingOffer,
    AfterMacEndingOffer,
    BeforeMacNoticeOffer,
    AfterMacNoticeOffer,
    MacEndingRecoveryStarted,
    MacEndingRecoveryFinished,
    MacEndingRegistrationRecoveryScheduled,
    BeforePersonApprovalTurn,
    AfterPersonApprovalCommit,
    AfterIdleExpiryCommit,
    AfterIdleRenewalPlatformSendError,
    BeforePrivateEnrollmentInvalidation,
    BeforeIdleEnrollmentCleanup,
    AfterIdleEnrollmentCleanup,
    AfterTimerCommit,
    AfterEngineAttemptGate,
    AfterEngineLoad,
    AfterEngineCommit,
    BeforeEngineFailureWrite,
    AfterEngineAbsentLookup,
    BeforeControlClear,
    BeforeDriveGuard,
    BeforeRenewalApplyingSample,
    BeforeMachineAuthorityCloseWrite,
    AfterMachineFrameHandled,
    AfterMachineMailOffer,
    BeforeSignInSample,
    AfterSignInSample,
    AfterTicketFeedSnapshot,
}

impl From<CasePausePoint> for PausePoint {
    fn from(point: CasePausePoint) -> Self {
        match point {
            CasePausePoint::AfterReads => Self::AfterReads,
            CasePausePoint::AfterStoreApplied => Self::AfterStoreApplied,
            CasePausePoint::BeforeStoreCommit => Self::BeforeStoreCommit,
            CasePausePoint::BeforeWorkspaceRequestApplying => Self::BeforeWorkspaceRequestApplying,
            CasePausePoint::BeforeCentralMailApplying => Self::BeforeCentralMailApplying,
            CasePausePoint::AfterWorkspaceExecute => Self::AfterWorkspaceExecute,
            CasePausePoint::EngineCompletionEntered => Self::EngineCompletionEntered,
            CasePausePoint::BeforeDueContinuation => Self::BeforeDueContinuation,
            CasePausePoint::BeforeDeferredDueWork => Self::BeforeDeferredDueWork,
            CasePausePoint::BeforeLinkReplyWrite => Self::BeforeLinkReplyWrite,
            CasePausePoint::BeforePrivateReplySinkReads => Self::BeforePrivateReplySinkReads,
            CasePausePoint::BeforeHeaderOnlyReplyTurn => Self::BeforeHeaderOnlyReplyTurn,
            CasePausePoint::BeforeDueAlarmPublication => Self::BeforeDueAlarmPublication,
            CasePausePoint::AfterNoticesCommitted => Self::AfterNoticesCommitted,
            CasePausePoint::BeforeDrainCommit => Self::BeforeDrainCommit,
            CasePausePoint::AfterDrainCommit => Self::AfterDrainCommit,
            CasePausePoint::BeforeTimerCommit => Self::BeforeTimerCommit,
            CasePausePoint::BeforeWakeRequestCommit => Self::BeforeWakeRequestCommit,
            CasePausePoint::BeforeReceiptTransaction => Self::BeforeReceiptTransaction,
            CasePausePoint::BeforeMachineLinkWelcome => Self::BeforeMachineLinkWelcome,
            CasePausePoint::AfterMachineLinkWelcome => Self::AfterMachineLinkWelcome,
            CasePausePoint::BeforeSessionTransaction => Self::BeforeSessionTransaction,
            CasePausePoint::AfterCentralCallDispatch => Self::AfterCentralCallDispatch,
            CasePausePoint::BeforeApprovalCommit => Self::BeforeApprovalCommit,
            CasePausePoint::ApprovalEndingNeverReached => Self::ApprovalEndingNeverReached,
            CasePausePoint::ApprovalEndingAnswerApplied => Self::ApprovalEndingAnswerApplied,
            CasePausePoint::BeforeApprovalEndingWrite => Self::BeforeApprovalEndingWrite,
            CasePausePoint::BeforeApprovalEndingEnqueue => Self::BeforeApprovalEndingEnqueue,
            CasePausePoint::BeforeApprovalCarrierTurn => Self::BeforeApprovalCarrierTurn,
            CasePausePoint::BeforeParentApprovalTransaction => {
                Self::BeforeParentApprovalTransaction
            }
            CasePausePoint::AfterApprovalNoticeRecovery => Self::AfterApprovalNoticeRecovery,
            CasePausePoint::BeforeMacEndingOffer => Self::BeforeMacEndingOffer,
            CasePausePoint::AfterMacEndingOffer => Self::AfterMacEndingOffer,
            CasePausePoint::BeforeMacNoticeOffer => Self::BeforeMacNoticeOffer,
            CasePausePoint::AfterMacNoticeOffer => Self::AfterMacNoticeOffer,
            CasePausePoint::MacEndingRecoveryStarted => Self::MacEndingRecoveryStarted,
            CasePausePoint::MacEndingRecoveryFinished => Self::MacEndingRecoveryFinished,
            CasePausePoint::MacEndingRegistrationRecoveryScheduled => {
                Self::MacEndingRegistrationRecoveryScheduled
            }
            CasePausePoint::BeforeParentApprovalReply => Self::BeforeParentApprovalReply,
            CasePausePoint::BeforeSessionReattachReply => Self::BeforeSessionReattachReply,
            CasePausePoint::BeforeApprovalNoticeWrite => Self::BeforeApprovalNoticeWrite,
            CasePausePoint::BeforeScheduleStartWrite => Self::BeforeScheduleStartWrite,
            CasePausePoint::AfterApprovalNoticeAttempt => Self::AfterApprovalNoticeAttempt,
            CasePausePoint::BeforePersonApprovalTurn => Self::BeforePersonApprovalTurn,
            CasePausePoint::AfterPersonApprovalCommit => Self::AfterPersonApprovalCommit,
            CasePausePoint::AfterIdleExpiryCommit => Self::AfterIdleExpiryCommit,
            CasePausePoint::AfterIdleRenewalPlatformSendError => {
                Self::AfterIdleRenewalPlatformSendError
            }
            CasePausePoint::BeforePrivateEnrollmentInvalidation => {
                Self::BeforePrivateEnrollmentInvalidation
            }
            CasePausePoint::BeforeIdleEnrollmentCleanup => Self::BeforeIdleEnrollmentCleanup,
            CasePausePoint::AfterIdleEnrollmentCleanup => Self::AfterIdleEnrollmentCleanup,
            CasePausePoint::AfterTimerCommit => Self::AfterTimerCommit,
            CasePausePoint::AfterEngineAttemptGate => Self::AfterEngineAttemptGate,
            CasePausePoint::AfterEngineLoad => Self::AfterEngineLoad,
            CasePausePoint::AfterEngineCommit => Self::AfterEngineCommit,
            CasePausePoint::BeforeEngineFailureWrite => Self::BeforeEngineFailureWrite,
            CasePausePoint::AfterEngineAbsentLookup => Self::AfterEngineAbsentLookup,
            CasePausePoint::BeforeControlClear => Self::BeforeControlClear,
            CasePausePoint::BeforeDriveGuard => Self::BeforeDriveGuard,
            CasePausePoint::BeforeRenewalApplyingSample => Self::BeforeRenewalApplyingSample,
            CasePausePoint::BeforeMachineAuthorityCloseWrite => {
                Self::BeforeMachineAuthorityCloseWrite
            }
            CasePausePoint::AfterMachineFrameHandled => Self::AfterMachineFrameHandled,
            CasePausePoint::AfterMachineMailOffer => Self::AfterMachineMailOffer,
            CasePausePoint::BeforeSignInSample => Self::BeforeSignInSample,
            CasePausePoint::AfterSignInSample => Self::AfterSignInSample,
            CasePausePoint::AfterTicketFeedSnapshot => Self::AfterTicketFeedSnapshot,
        }
    }
}
impl From<PausePoint> for CasePausePoint {
    fn from(point: PausePoint) -> Self {
        match point {
            PausePoint::AfterReads => Self::AfterReads,
            PausePoint::AfterStoreApplied => Self::AfterStoreApplied,
            PausePoint::BeforeStoreCommit => Self::BeforeStoreCommit,
            PausePoint::BeforeWorkspaceRequestApplying => Self::BeforeWorkspaceRequestApplying,
            PausePoint::BeforeCentralMailApplying => Self::BeforeCentralMailApplying,
            PausePoint::AfterWorkspaceExecute => Self::AfterWorkspaceExecute,
            PausePoint::EngineCompletionEntered => Self::EngineCompletionEntered,
            PausePoint::BeforeDueContinuation => Self::BeforeDueContinuation,
            PausePoint::BeforeDeferredDueWork => Self::BeforeDeferredDueWork,
            PausePoint::BeforeLinkReplyWrite => Self::BeforeLinkReplyWrite,
            PausePoint::BeforePrivateReplySinkReads => Self::BeforePrivateReplySinkReads,
            PausePoint::BeforeHeaderOnlyReplyTurn => Self::BeforeHeaderOnlyReplyTurn,
            PausePoint::BeforeDueAlarmPublication => Self::BeforeDueAlarmPublication,
            PausePoint::AfterNoticesCommitted => Self::AfterNoticesCommitted,
            PausePoint::BeforeDrainCommit => Self::BeforeDrainCommit,
            PausePoint::AfterDrainCommit => Self::AfterDrainCommit,
            PausePoint::BeforeTimerCommit => Self::BeforeTimerCommit,
            PausePoint::BeforeWakeRequestCommit => Self::BeforeWakeRequestCommit,
            PausePoint::BeforeReceiptTransaction => Self::BeforeReceiptTransaction,
            PausePoint::BeforeMachineLinkWelcome => Self::BeforeMachineLinkWelcome,
            PausePoint::AfterMachineLinkWelcome => Self::AfterMachineLinkWelcome,
            PausePoint::BeforeSessionTransaction => Self::BeforeSessionTransaction,
            PausePoint::AfterCentralCallDispatch => Self::AfterCentralCallDispatch,
            PausePoint::BeforeApprovalCommit => Self::BeforeApprovalCommit,
            PausePoint::ApprovalEndingNeverReached => Self::ApprovalEndingNeverReached,
            PausePoint::ApprovalEndingAnswerApplied => Self::ApprovalEndingAnswerApplied,
            PausePoint::BeforeApprovalEndingWrite => Self::BeforeApprovalEndingWrite,
            PausePoint::BeforeApprovalEndingEnqueue => Self::BeforeApprovalEndingEnqueue,
            PausePoint::BeforeApprovalCarrierTurn => Self::BeforeApprovalCarrierTurn,
            PausePoint::BeforeParentApprovalTransaction => Self::BeforeParentApprovalTransaction,
            PausePoint::BeforeParentApprovalReply => Self::BeforeParentApprovalReply,
            PausePoint::BeforeSessionReattachReply => Self::BeforeSessionReattachReply,
            PausePoint::BeforeApprovalNoticeWrite => Self::BeforeApprovalNoticeWrite,
            PausePoint::BeforeScheduleStartWrite => Self::BeforeScheduleStartWrite,
            PausePoint::AfterApprovalNoticeAttempt => Self::AfterApprovalNoticeAttempt,
            PausePoint::AfterApprovalNoticeRecovery => Self::AfterApprovalNoticeRecovery,
            PausePoint::BeforeMacEndingOffer => Self::BeforeMacEndingOffer,
            PausePoint::AfterMacEndingOffer => Self::AfterMacEndingOffer,
            PausePoint::BeforeMacNoticeOffer => Self::BeforeMacNoticeOffer,
            PausePoint::AfterMacNoticeOffer => Self::AfterMacNoticeOffer,
            PausePoint::MacEndingRecoveryStarted => Self::MacEndingRecoveryStarted,
            PausePoint::MacEndingRecoveryFinished => Self::MacEndingRecoveryFinished,
            PausePoint::MacEndingRegistrationRecoveryScheduled => {
                Self::MacEndingRegistrationRecoveryScheduled
            }
            PausePoint::BeforePersonApprovalTurn => Self::BeforePersonApprovalTurn,
            PausePoint::AfterPersonApprovalCommit => Self::AfterPersonApprovalCommit,
            PausePoint::AfterIdleExpiryCommit => Self::AfterIdleExpiryCommit,
            PausePoint::AfterIdleRenewalPlatformSendError => {
                Self::AfterIdleRenewalPlatformSendError
            }
            PausePoint::BeforePrivateEnrollmentInvalidation => {
                Self::BeforePrivateEnrollmentInvalidation
            }
            PausePoint::BeforeIdleEnrollmentCleanup => Self::BeforeIdleEnrollmentCleanup,
            PausePoint::AfterIdleEnrollmentCleanup => Self::AfterIdleEnrollmentCleanup,
            PausePoint::AfterTimerCommit => Self::AfterTimerCommit,
            PausePoint::AfterEngineAttemptGate => Self::AfterEngineAttemptGate,
            PausePoint::AfterEngineLoad => Self::AfterEngineLoad,
            PausePoint::AfterEngineCommit => Self::AfterEngineCommit,
            PausePoint::BeforeEngineFailureWrite => Self::BeforeEngineFailureWrite,
            PausePoint::AfterEngineAbsentLookup => Self::AfterEngineAbsentLookup,
            PausePoint::BeforeControlClear => Self::BeforeControlClear,
            PausePoint::BeforeDriveGuard => Self::BeforeDriveGuard,
            PausePoint::BeforeRenewalApplyingSample => Self::BeforeRenewalApplyingSample,
            PausePoint::BeforeMachineAuthorityCloseWrite => Self::BeforeMachineAuthorityCloseWrite,
            PausePoint::AfterMachineFrameHandled => Self::AfterMachineFrameHandled,
            PausePoint::AfterMachineMailOffer => Self::AfterMachineMailOffer,
            PausePoint::BeforeSignInSample => Self::BeforeSignInSample,
            PausePoint::AfterSignInSample => Self::AfterSignInSample,
            PausePoint::AfterTicketFeedSnapshot => Self::AfterTicketFeedSnapshot,
        }
    }
}
