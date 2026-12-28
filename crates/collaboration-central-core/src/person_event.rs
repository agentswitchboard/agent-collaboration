//! What one person's event leaves for the writer of its reply.

/// Whether the event changed stored rows, and the turns that its reply releases.
#[derive(Default)]
pub(crate) struct PersonEvent {
    pub(crate) committed: bool,
    pub(crate) turns: fleet_runtime::ReplyTurns,
}
