//! Capture scheduled runs before the driver settles accepted attempts.
use std::{collections::HashSet, path::Path};
use switchboard_machine_core_store::{MACHINE_LOCAL_DATABASE, ScheduleAttemptStore};
use switchboard_session_events::RepairedTurn;

pub(crate) struct RestartEvidence {
    pub(super) scheduled: HashSet<String>,
}

pub(crate) async fn restart_evidence(
    root: &Path,
    turns: &[RepairedTurn],
) -> Option<RestartEvidence> {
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
    Some(RestartEvidence { scheduled })
}
