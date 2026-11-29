//! The single-use record of admitted person link bearers.
//!
//! Admission runs [`claim_person_link_token`]'s two statements as one batch
//! under the organization's turn: expired records are pruned, then the
//! bearer's `jti` is inserted unless it is already recorded.
use crate::authorization_floor_store::{checked_proof_statement, integer};
use crate::person_proof::PersonLinkTokenId;
use central_storage::{GuardedStatement, SqlValue, StoreFailure};
use fleet_runtime_ports::guarded_statements::{any, exact};

/// Removes every record whose bearer can no longer verify at `now_ms`, then
/// records `token_id` until `token_expires_at_ms`. The second statement changes
/// no row when the bearer was already used, which fails the batch's guard.
pub fn claim_person_link_token(
    token_id: PersonLinkTokenId,
    token_expires_at_ms: i64,
    now_ms: i64,
) -> Result<[GuardedStatement; 2], StoreFailure> {
    let now = integer(now_ms, "login_used_client_link_jtis.created_at")?;
    let prune = checked_proof_statement!(
        write "src/person_proof_queries/prune_used_client_link_jtis.sql",
        [now.clone()]
    );
    let reserve = checked_proof_statement!(
        write "src/person_proof_queries/reserve_client_link_jti.sql",
        [
            SqlValue::Text(token_id.uuid().to_string()),
            integer(token_expires_at_ms, "login_used_client_link_jtis.expires_at")?,
            now,
        ]
    );
    Ok([
        any(prune.statement.sql, prune.statement.args),
        exact(reserve.statement.sql, reserve.statement.args),
    ])
}

#[cfg(test)]
#[path = "person_link_token_store_test.rs"]
mod tests;
