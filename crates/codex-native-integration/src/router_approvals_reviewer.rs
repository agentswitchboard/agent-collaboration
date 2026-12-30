//! The reviewer Router requests from Codex for its own threads.
use serde_json::{Map, Value, json};

pub const ROUTER_APPROVALS_REVIEWER: &str = "auto_review";

#[must_use]
pub fn is_auto_approvals_reviewer(value: &str) -> bool {
    matches!(value, ROUTER_APPROVALS_REVIEWER | "guardian_subagent")
}

/// Codex retains the saved reviewer when the field is absent. A loaded thread
/// applies the override on turn/start even if it ignored it on thread/resume.
pub fn set_router_approvals_reviewer(params: &mut Map<String, Value>) {
    params.insert("approvalsReviewer".into(), json!(ROUTER_APPROVALS_REVIEWER));
}
