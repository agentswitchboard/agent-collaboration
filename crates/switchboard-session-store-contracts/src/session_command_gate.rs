/// The saved state mirrored from Central, independent of whether the harness is loaded.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SessionDesiredState {
    #[default]
    Open,
    Closed {
        closed_at_ms: i64,
    },
    Archived,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SavedSessionCommand {
    Prompt,
    Load,
    Resume,
    Steer,
    Queue,
    Rename,
    Interrupt,
    Compact,
    Fork,
    Message,
    Wake,
    Schedule,
    Close,
    Reopen,
    Archive,
    Read,
    Replay,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SessionCommandRefusal {
    #[error("session closed — reopen explicitly before loading or prompting")]
    Closed,
    #[error("session archived")]
    Archived,
}
impl SessionDesiredState {
    /// Checks saved state. Caller authority and harness support are checked separately.
    pub fn authorize(self, command: SavedSessionCommand) -> Result<(), SessionCommandRefusal> {
        use SavedSessionCommand as C;
        match command {
            C::Read | C::Replay | C::Fork | C::Archive => Ok(()),
            C::Close | C::Reopen => match self {
                Self::Archived => Err(SessionCommandRefusal::Archived),
                Self::Open | Self::Closed { .. } => Ok(()),
            },
            C::Prompt
            | C::Load
            | C::Resume
            | C::Steer
            | C::Queue
            | C::Rename
            | C::Interrupt
            | C::Compact
            | C::Message
            | C::Wake
            | C::Schedule => match self {
                Self::Open => Ok(()),
                Self::Closed { .. } => Err(SessionCommandRefusal::Closed),
                Self::Archived => Err(SessionCommandRefusal::Archived),
            },
        }
    }
}
#[cfg(test)]
#[path = "session_command_gate_test.rs"]
mod tests;
