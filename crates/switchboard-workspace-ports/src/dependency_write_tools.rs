//! Arguments of the Central-backed tools that add and remove deliverable dependencies.
//!
//! Each is an immediate write: the caller may send its own request ID for a safe resend within
//! 24 hours (R11); without one, the Router mints a fresh UUIDv7 from the injected clock.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_model::{DeliverableId, DependencyId, RequestId};

use crate::link_tool_result::LinkToolArguments;
use crate::workspace_tools::{SessionId, WorkspaceId};
use crate::workspace_write_tools::WORKSPACE_WRITE_REMOVED_INPUTS;
use central_tool_port::RemovedField;

pub const DEPENDENCY_ADD_DESCRIPTION: &str = "Add one dependency edge in Central by workspaceId so blocking blocks blocked. Both deliverables must belong to the same project, duplicates are refused, and cycles are refused. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";
pub const DEPENDENCY_REMOVE_DESCRIPTION: &str = "Remove one deliverable dependency edge in Central by workspaceId and dependencyId. Removing an unknown dependency is refused. It applies at once. Pass your own requestId to resend safely; without one the Router makes a fresh one. Report your current callerSessionId.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyAddArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    /// The prerequisite deliverable that blocks the other.
    pub blocking: DeliverableId,
    /// The deliverable waiting on blocking.
    pub blocked: DeliverableId,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for DependencyAddArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyRemoveArguments {
    pub caller_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub dependency_id: DependencyId,
    /// The caller's own write ID, for a safe resend.
    #[serde(default)]
    pub request_id: Option<RequestId>,
}

impl LinkToolArguments for DependencyRemoveArguments {
    const REMOVED_INPUTS: &'static [(&'static str, RemovedField)] = WORKSPACE_WRITE_REMOVED_INPUTS;
}
