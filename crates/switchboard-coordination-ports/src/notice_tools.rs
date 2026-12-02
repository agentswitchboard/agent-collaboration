//! The board-notice tool's contract: how often Central writes board notices into the calling
//! session, shared by the CLI, the MCP server and the application.
//!
//! `notice_cadence_set` is an immediate Central write served on the coordination endpoint. Its
//! result is the Central-backed tools' one result, so a refusal reads the same on every door.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use central_tool_port::{LinkToolArguments, RemovedField};
pub use workspace_ids::{RequestId, SessionId};
pub use workspace_model::central_mail::NoticeCadence;

pub const NOTICE_CADENCE_SET_DESCRIPTION: &str = "Set how often Central writes board notices into your session, across every workspace: m15 (every 15 minutes, the default), m25 or m55. Central keeps the setting. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const NOTICE_CLI_HELP: &str =
    "  notice cadence-set --cadence m15|m25|m55 [--request-id UUID] [--json]\n";

/// The inputs this tool refuses by name rather than as unknown fields.
const NOTICE_CADENCE_SET_REMOVED_INPUTS: &[(&str, RemovedField)] = &[
    ("protocolVersion", RemovedField::ProtocolVersion),
    ("actingFor", RemovedField::ActingFor),
];

/// The calling session asks Central to write its board notices at one cadence.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NoticeCadenceSetArguments {
    pub caller_session_id: SessionId,
    /// m15, m25 or m55: every 15, 25 or 55 minutes.
    pub cadence: NoticeCadence,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for NoticeCadenceSetArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] =
        NOTICE_CADENCE_SET_REMOVED_INPUTS;
}

/// The words a cadence is read back in: its name and its interval.
#[must_use]
pub const fn notice_cadence_words(cadence: NoticeCadence) -> (&'static str, &'static str) {
    match cadence {
        NoticeCadence::M15 => ("m15", "every 15 minutes"),
        NoticeCadence::M25 => ("m25", "every 25 minutes"),
        NoticeCadence::M55 => ("m55", "every 55 minutes"),
    }
}

#[cfg(test)]
#[path = "notice_tools_test.rs"]
mod tests;
