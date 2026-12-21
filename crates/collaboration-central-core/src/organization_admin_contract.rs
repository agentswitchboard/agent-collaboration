//! The retained answers of an organization's ledgered admin operations.
use fleet_contracts::WorkspaceView;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Validated retained JSON, replayed without another serialization.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RetainedOrganizationAdminAnswer {
    text: String,
}

/// A workspace create's answer as the request log retains it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum OrganizationAdminResult {
    Applied { workspace: WorkspaceView },
    Refused { reason: AdminRefusal },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AdminRefusal {
    NameInUse,
    NotPermitted,
    SecondFactorRequired,
    RefreshRequired,
    AuthorizationSyncRequired,
    Expired,
    RequestTime,
    RequestReused,
    /// The same operation ID arrived with a different request.
    Conflict,
    Rejected,
    /// No failure record has this attempt ID (or a concurrent retry took it).
    NotFound,
    /// The record is failing, not retired.
    NotRetired,
    /// Only wake timers, automation timers and notice windows support discard.
    DiscardUnsupported,
    /// The subject moved; nothing changed.
    Stale,
    /// Discard on a retired subject whose row will not decode; nothing changed.
    SubjectUnreadable,
}
