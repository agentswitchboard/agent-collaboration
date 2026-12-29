//! Join shutdown snapshots with the repaired log before the schedule driver starts.
use collaboration_protocol::ProviderIdentity;
use std::{collections::HashSet, path::Path, sync::Arc};
use switchboard_machine_core_store::{MACHINE_LOCAL_DATABASE, ScheduleAttemptStore};
use switchboard_session_events::{RepairedTurn, SessionLogWriter, session_log_input};
use switchboard_session_log::TurnEndOutcome;
use switchboard_session_store::{PendingRestartTurn, ProviderOperationStore};
use tokio::sync::Mutex;

pub(crate) struct PreparedRestartRecovery {
    pub(super) turns: Vec<RepairedTurn>,
    pub(super) scheduled: HashSet<String>,
}

#[cfg(test)]
impl PreparedRestartRecovery {
    pub(crate) fn turns_for_test(&self) -> &[RepairedTurn] {
        &self.turns
    }
}

pub(crate) async fn record_running_turns(
    supervisor: &crate::ExternalProviderSupervisor,
    store: &Mutex<ProviderOperationStore>,
) {
    let turns = supervisor.running_turns();
    let now_ms = supervisor.clock().utc_now().timestamp_millis();
    for turn in turns {
        if let Err(error) = store
            .lock()
            .await
            .record_pending_restart_turn(
                &turn.target,
                &turn.turn_id.0.hyphenated().to_string(),
                turn.agent_turn_id.as_deref(),
                now_ms,
            )
            .await
        {
            tracing::warn!(%error, "cannot save interrupted turn before shutdown");
        }
    }
}

fn graceful_turn(turn: PendingRestartTurn) -> Option<RepairedTurn> {
    let board = ProviderIdentity::session_to_board(&turn.target).ok()?;
    Some(RepairedTurn {
        session: session_log_input(&board).session_key,
        turn_id: turn.turn_id.parse().ok()?,
        agent_turn_id: turn.agent_turn_id,
        started_at_ms: turn.recorded_at_ms,
    })
}

pub(crate) async fn prepare_restart_evidence(
    root: &Path,
    repaired_turns: &[RepairedTurn],
    store: Option<&Arc<Mutex<ProviderOperationStore>>>,
    log: Option<&SessionLogWriter>,
) -> Option<PreparedRestartRecovery> {
    let mut turns = repaired_turns.to_vec();
    if let Some(store) = store {
        let pending = store.lock().await.take_pending_restart_turns().await;
        let pending = pending.unwrap_or_else(|error| {
            tracing::warn!(%error, "cannot read interrupted turns saved at shutdown");
            Vec::new()
        });
        // A crash after the shutdown snapshot can leave both records for the same turn.
        let identity = |turn: &RepairedTurn| {
            (
                turn.session.as_str().to_owned(),
                turn.turn_id.as_str().to_owned(),
            )
        };
        let mut seen: HashSet<_> = repaired_turns.iter().map(identity).collect();
        for turn in pending.into_iter().filter_map(graceful_turn) {
            let key = identity(&turn);
            if seen.contains(&key) {
                continue;
            }
            if let Some(log) = log {
                match log.turn_end_outcome(&turn.session, &turn.turn_id).await {
                    Ok(Some(TurnEndOutcome::Ended)) => continue,
                    Ok(Some(TurnEndOutcome::Lost) | None) => {}
                    Err(error) => {
                        tracing::warn!(%error, "cannot read saved outcome for pending restart turn; skipping");
                        continue;
                    }
                }
            }
            seen.insert(key);
            turns.push(turn);
        }
    }
    if turns.is_empty() {
        return None;
    }
    let Ok(mut store) = ScheduleAttemptStore::open(&root.join(MACHINE_LOCAL_DATABASE)).await else {
        tracing::warn!("restart recovery unavailable: cannot open schedule attempts");
        return None;
    };
    let accepted = store.accepted_without_terminal().await;
    if store.close().await.is_err() {
        tracing::warn!("could not close restart schedule reader");
    }
    let Ok(rows) = accepted else {
        tracing::warn!("restart recovery unavailable: cannot read schedule attempts");
        return None;
    };
    let scheduled = rows.into_iter().filter_map(|row| row.session_id).collect();
    Some(PreparedRestartRecovery { turns, scheduled })
}
