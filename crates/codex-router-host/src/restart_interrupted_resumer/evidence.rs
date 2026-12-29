//! Capture scheduled runs before the driver settles accepted attempts.
use collaboration_protocol::ProviderIdentity;
use std::{collections::HashSet, path::Path, sync::Arc};
use switchboard_machine_core_store::{MACHINE_LOCAL_DATABASE, ScheduleAttemptStore};
use switchboard_session_events::{RepairedTurn, session_log_input};
use switchboard_session_store::{PendingRestartTurn, ProviderOperationStore};
use tokio::sync::Mutex;

pub(crate) struct PreparedRestartRecovery {
    pub(super) turns: Vec<RepairedTurn>,
    pub(super) scheduled: HashSet<String>,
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
) -> Option<PreparedRestartRecovery> {
    let mut turns = repaired_turns.to_vec();
    if let Some(store) = store {
        match store.lock().await.take_pending_restart_turns().await {
            Ok(pending) => turns.extend(pending.into_iter().filter_map(graceful_turn)),
            Err(error) => tracing::warn!(%error, "cannot read interrupted turns saved at shutdown"),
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
