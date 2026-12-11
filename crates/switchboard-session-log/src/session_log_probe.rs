//! The named points inside a save where a crash test may stop the process (V21, V34, V37),
//! and, with the `test-support` feature only, the probe a save calls at each of them.

/// Points inside a group's save where a fault probe may stop the process (V21).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionLogFaultPoint {
    GroupBegun,
    EventInserted,
    ViewUpdated,
    SearchUpdated,
    DraftsDeleted,
    HeadMoved,
    DraftSaved,
    BeforeCommit,
    AfterCommit,
    RepairBegun,
    RepairEventInserted,
    RepairBeforeCommit,
    RepairAfterCommit,
    /// A restart's pause of one session's waiting prompts (D35) is written, head moved, and
    /// not yet committed.
    RestartPauseBeforeCommit,
}

/// Called at each fault point the save reaches.
#[cfg(feature = "test-support")]
pub type SessionLogProbe = Box<dyn Fn(SessionLogFaultPoint) + Send + Sync>;

#[cfg(feature = "test-support")]
pub(crate) fn hit(probe: Option<&SessionLogProbe>, point: SessionLogFaultPoint) {
    if let Some(probe) = probe {
        probe(point);
    }
}
