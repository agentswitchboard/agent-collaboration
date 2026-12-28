//! The named steps of a command, where a crash test kills the owner (V29, V39). Production
//! passes [`NoCommandSteps`]; the crash child aborts the process at one chosen step.

/// One step of a command, reached just after the save or call it names.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum CommandStep {
    /// A body was flushed to the store, before its receipt (R78).
    BodyFlushed,
    /// The receipt ("received" or "queued") was flushed (R61).
    ReceiptFlushed,
    /// The claim and the turn's admission identity were flushed (R61).
    ClaimFlushed,
    /// A prompt's whole body was read and verified, before its claim (R79), and before the
    /// check at effect is made again.
    PromptBodyRead,
    /// A stop's own claim save found the disk unwritable, before the stop is sent once (D46)
    /// and before the check at effect is made again.
    StopClaimSaveFailed,
    /// The turn-end watch subscribed but has not yet checked that the log exists.
    #[cfg(feature = "test-support")]
    TurnEndSubscribed,
    /// Hold the command owner after an unsuccessful recording operation.
    #[cfg(feature = "test-support")]
    QueueRecordingFailed,
    /// The agent answered a prompt, before the placement was saved.
    AgentAnswered,
    /// The placement and the user message were flushed (R71).
    PlacementFlushed,
    /// A queue change was flushed (R67).
    QueueChangeFlushed,
    /// The title event was flushed (R75).
    TitleFlushed,
    /// The agent forked, before the new session was registered (R76).
    ForkAnswered,
    /// Central registered the forked session.
    ForkRegistered,
    /// Read the parent log to resolve an unconfirmed fork save.
    ForkReceiptChecked,
}

/// Told each step as the owner reaches it.
pub trait CommandStepProbe: Send + Sync {
    fn reached(&self, step: CommandStep);

    /// Observe the stage allocation after each successful append in storage tests.
    #[cfg(feature = "test-support")]
    fn stage_buffer(&self, _address: usize, _len: usize, _capacity: usize) {}
}

/// The production probe: does nothing.
pub struct NoCommandSteps;

impl CommandStepProbe for NoCommandSteps {
    fn reached(&self, _step: CommandStep) {}
}
