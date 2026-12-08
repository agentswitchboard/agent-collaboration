//! Reads of the real Tokio Central's session rows for the joined stack's assertions.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Joined E2E reads fail immediately on a broken fixture store."
)]
use central_storage::{SqlValue, Statement};

use super::fixture::TwoMacRemoteCreateStack;

/// The rows `sql` answers with its one text argument `arg`, read from Central's store.
pub(super) async fn central_rows(
    stack: &TwoMacRemoteCreateStack,
    sql: &'static str,
    arg: &str,
) -> Vec<Vec<SqlValue>> {
    stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .read(Statement {
            sql,
            args: vec![SqlValue::Text(arg.to_owned())],
        })
        .await
        .unwrap()
        .rows
}

/// The delegates Central recorded under `parent_central_id`, as `(machine, agent session)`.
pub(super) async fn delegates_of(
    stack: &TwoMacRemoteCreateStack,
    parent_central_id: &str,
) -> Vec<(String, String)> {
    central_rows(
        stack,
        "SELECT s.current_machine_id, s.current_agent_session_id \
         FROM actor_machine_sessions s \
         JOIN actor_delegates d ON d.delegate_session_id = s.central_session_id \
         WHERE d.parent_session_id = ? ORDER BY s.current_agent_session_id",
        parent_central_id,
    )
    .await
    .into_iter()
    .map(|row| match row.as_slice() {
        [SqlValue::Text(machine), SqlValue::Text(agent)] => (machine.clone(), agent.clone()),
        other => panic!("unexpected delegate row {other:?}"),
    })
    .collect()
}
