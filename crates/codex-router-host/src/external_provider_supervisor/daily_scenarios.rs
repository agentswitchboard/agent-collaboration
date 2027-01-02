#[derive(Clone, Copy)]
pub(super) enum DriverScenario {
    Fork { transcript: Option<&'static str> },
    ForkWithoutModes { archived: bool },
    Archive,
    InterruptedArchive,
    InterruptedOpenArchive,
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
                    | Scenario::LoadDuringClose(_)
                    | Scenario::ManagedLostPlacement
            )
        )
    }
}

/// Scenarios exercised through the shared Case fixture.
#[derive(Clone, Copy)]
pub(super) enum Scenario {
    SideQuestion { transcript: Option<&'static str> },
    SideKeep,
    SideDispose,
    ForkFailure(super::fork_reasons::Failure),
    ManagedFork,
    ManagedCompact,
    ManagedColdControl,
    LoadDuringClose(super::unbound_close::ClosePath),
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
