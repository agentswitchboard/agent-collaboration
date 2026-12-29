//! Central observations carry closed classifications and bounded, log-safe row IDs.
use central_storage::StoreFailure;
use fleet_runtime_ports::SkippedStoredRows;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoredList {
    BoardItems,
    Areas,
    Projects,
    Threads,
    Posts,
    Inbox,
    WorkLog,
    Workspaces,
    Machines,
    Approvals,
    RetiredAttempts,
    PersonSessions,
    EndedSessionsSince,
    RegisteredSessions,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActorDisplaySurface {
    AgentReply,
    RequestStatus,
    WebBoards,
    WebInbox,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum UnknownActorReason {
    NoIdentity,
    BindingGone,
    NoDisplayForm,
    Contradictory,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActorDisplayFailure {
    Unknown(UnknownActorReason),
    LookupFailed(StoreFailure),
}

impl std::fmt::Display for ActorDisplayFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A corrupt column label is free text and must never reach either log.
        match self {
            Self::Unknown(reason) => write!(f, "{reason:?}"),
            Self::LookupFailed(StoreFailure::Unavailable) => {
                f.write_str("LookupFailed(Unavailable)")
            }
            Self::LookupFailed(StoreFailure::AnswerLost) => f.write_str("LookupFailed(AnswerLost)"),
            Self::LookupFailed(StoreFailure::Corrupt { .. }) => {
                f.write_str("LookupFailed(Corrupt)")
            }
            Self::LookupFailed(StoreFailure::AlarmUnpublishable { .. }) => {
                f.write_str("LookupFailed(AlarmUnpublishable)")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalOfferKind {
    Ending,
    Notice,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalOfferStage {
    Claim,
    Write,
    Reply,
    Save,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalOfferMissCause {
    NeverReached,
    AnswerLost,
    UnknownCall,
    WrongTarget,
    NotPermitted,
    SessionProofNotAccepted,
    CentralFault,
    AuthorityLapsed {
        cause: central_link_protocol::MachineLinkCloseCode,
    },
    HolderNotReady,
    StopOwed,
    NotHere,
    SaveUnconfirmed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalEndingKind {
    Decided,
    Cancelled,
    TimedOut,
}

/// Why the Mac's answer could not be saved.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApprovalAnswerSaveCause {
    /// The store's own failure, which names the damaged column or the refused alarm.
    Store(central_storage::StoreFailure),
    GuardChanged,
    LifecycleRefused,
    LoanWiringFault,
    CustodyMismatch,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApprovalDeliveryFaultKind {
    ConflictingEnding {
        ending: ApprovalEndingKind,
    },
    SaveFailed {
        attempt: u8,
        cause: ApprovalAnswerSaveCause,
    },
    ReconcileFailed {
        cause: central_storage::StoreFailure,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CentralObservation {
    UnreadableStoredRows {
        list: StoredList,
        skipped: SkippedStoredRows,
    },
    UnresolvedDisplayActors {
        organization: fleet_identity_protocol::OrganizationId,
        workspace: Option<workspace_model::WorkspaceId>,
        surface: ActorDisplaySurface,
        reason: ActorDisplayFailure,
        count: usize,
    },
    MacCallLedgerSaturated {
        capacity: usize,
    },
    ApprovalOfferMissed {
        request_id: workspace_ids::ApprovalRequestId,
        kind: ApprovalOfferKind,
        stage: ApprovalOfferStage,
        cause: ApprovalOfferMissCause,
        try_number: u8,
        waiting_for_event: bool,
    },
    ApprovalDeliveryFault {
        request_id: workspace_ids::ApprovalRequestId,
        fault: ApprovalDeliveryFaultKind,
    },
    EngineAlarmNotPublished {
        failure: central_storage::StoreFailure,
    },
    EngineStoreDown {
        kind: central_engine_model::MachineKind,
        key: central_engine_model::InstanceKey,
        failure: central_storage::StoreFailure,
    },
    /// Totals for one committed workspace page, without recipient identities.
    WorkspaceNoticeSkips {
        workspace: workspace_model::WorkspaceId,
        unresolved: usize,
        unreadable: usize,
        expired: usize,
    },
    EngineItemFailed {
        kind: central_engine_model::MachineKind,
        key: central_engine_model::InstanceKey,
        failure: central_engine_model::ItemFailureClass,
        count: u32,
        retired: bool,
        /// The workspaces a notice unit failure affected; empty for machine subjects.
        workspaces: Vec<workspace_model::WorkspaceId>,
    },
    /// A closed refusal classification; never statement bytes, key ids or tokens.
    OrganizationStatementRefused {
        organization: fleet_identity_protocol::OrganizationId,
        refusal: crate::FleetOrganizationStatementRefusal,
    },
}
