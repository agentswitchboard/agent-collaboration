//! The commands of ours that an agent runs without a question.

/// The first words of each allowed command. A longer command that starts with them is allowed
/// too, so a command stands here only if everything behind these words may run: `quota` does
/// not, because `quota refresh` changes something. `doctor` only ever reads.
pub const ALLOWED_COMMANDS: [&[&str]; 9] = [
    &["agent-collaboration"],
    &["agent-sessions"],
    &["codex-router", "session", "admit"],
    &["codex-router", "session", "default-workspace", "show"],
    &["codex-router", "session", "request-full-access"],
    &["codex-router", "doctor"],
    &["codex-router", "enrollment", "status"],
    &["codex-router", "host", "status"],
    &["codex-router", "central", "machines"],
];
