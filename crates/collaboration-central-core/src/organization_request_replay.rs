//! The 24-hour organization request log's replay (`data-and-access-spec`
//! DA-R7), shared by every person write that carries an operation id:
//! workspace governance and the MCP control plane. A write looks its operation
//! up first; a fresh one commits its answer in its own batch, so a retry after
//! a lost answer replays that answer instead of applying twice.
use central_storage::{GuardedStatement, StoreFailure};
use fleet_runtime_ports::{CentralStore, stored_values::json};
use serde::{Serialize, de::DeserializeOwned};
use workspace_model::{ActorIdentityId, RequestId, Timestamp};

/// What the request log holds for one operation identifier.
pub(crate) enum Retained<Answer> {
    /// Nothing within 24 hours: plan the operation.
    Absent,
    /// The same caller sent the same intent: answer as before.
    Same(Answer),
    /// Another caller or another intent used the identifier.
    Conflict,
}

/// The start of the retention window: rows older than this have expired.
pub(crate) fn cutoff(now: Timestamp) -> String {
    (now - chrono::Duration::hours(24)).to_rfc3339()
}

/// The intent digest of one request.
pub(crate) fn digest(request: &impl Serialize) -> Result<String, StoreFailure> {
    fleet_runtime::workspace_request_log::digest(request)
}

/// The answer retained for `operation`, if `actor` sent `digest` before.
pub(crate) async fn retained_answer<Answer: DeserializeOwned>(
    host: &impl CentralStore,
    operation: &RequestId,
    actor: &ActorIdentityId,
    digest: &str,
    now: Timestamp,
) -> Result<Retained<Answer>, StoreFailure> {
    let rows = host
        .read(fleet_request_log::lookup_organization_request(
            operation,
            &cutoff(now),
        ))
        .await?;
    let Some(retained) = fleet_request_log::decode_organization_request(&rows)? else {
        return Ok(Retained::Absent);
    };
    if &retained.caller != actor || retained.content_digest != digest {
        return Ok(Retained::Conflict);
    }
    json(&retained.answer, "runtime_request_log.answer").map(Retained::Same)
}

/// The statements that retain `answer` for `operation`, for the write's own
/// batch.
pub(crate) fn retention_statements(
    operation: &RequestId,
    actor: &ActorIdentityId,
    digest: &str,
    answer: &impl Serialize,
    now: Timestamp,
) -> Result<Vec<GuardedStatement>, StoreFailure> {
    fleet_request_log::retain_organization_request(
        operation,
        actor,
        digest,
        answer,
        &now.to_rfc3339(),
        &cutoff(now),
    )
}
