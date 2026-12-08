//! The message unit's and the wake unit's ports and the coordination tools' contracts: the
//! direct-message and wake tools' arguments, results, refusals and wording, the board-notice
//! cadence tool's arguments, the schedule and run-log tools' arguments, results, refusals,
//! wording and port, and the parent-session approval tools' arguments, results, refusals,
//! wording and port, shared by the CLI, the MCP server, the application and the units that
//! implement the ports.
pub mod approval_tools;
pub mod keep_warm_tools;
pub mod message_tools;
pub mod notice_tools;
pub mod schedule_tools;
pub mod wake_tools;
