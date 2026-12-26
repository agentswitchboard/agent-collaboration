#[derive(Clone, Copy)]
pub(super) enum DriverScenario {
    Fork,
    Archive,
    InterruptedArchive,
    RefuseClose,
    Case(Scenario),
}

impl DriverScenario {
    pub(super) fn uses_managed_account(self) -> bool {
        matches!(
            self,
            Self::Case(
                Scenario::ManagedFork
                    | Scenario::ManagedCompact
                    | Scenario::ManagedColdControl
                    | Scenario::ManagedLostPlacement
            )
        )
    }
}

/// Scenarios exercised through the shared Case fixture.
#[derive(Clone, Copy)]
pub(super) enum Scenario {
    ForkFailure(super::fork_reasons::Failure),
    ManagedFork,
    ManagedCompact,
    ManagedColdControl,
    ManagedLostPlacement,
    ForkAfterArchive,
    ForkAfterClose,
    ForkAfterDisconnect,
    ChildBindingDeadline,
    FinalSaveFailed,
    FinalSaveDeadline,
    FinalSaveDropped,
    LostRegister,
    CloseDrain,
    RevokedArchive,
    CompactRefusal,
    FreshCompactWhileBusy,
    NativeFork,
    LateFork,
    RefusedFork,
    DroppedLink,
    HeldFork,
    LateAgent,
    AgentCallerDropped,
    RegistrationCallerDropped,
    OfflineCallerDropped,
    BindingCallerDropped,
    SaveCallerDropped,
    HeldClose,
    ArchiveOffline,
    LostEnd,
    PromptTrace,
    CompactFailure,
}
