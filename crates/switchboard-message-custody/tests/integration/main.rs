mod batch_limits;
mod batch_replay;
mod board_notice_fairness;
mod board_notice_fixtures;
mod board_notice_handover;
mod board_notice_sigkill;
mod claim_ack_drain;
mod claim_recovery;
mod concurrent_inbox;
mod custody_shutdown;
mod custody_status;
mod custody_task;
mod direct_message_load;
mod direct_message_sigkill;
mod direct_message_v4_cases;
#[cfg(test)]
mod fallback_nudge;
mod faulted_overlay;
mod faulted_recovery;
mod faulty_outbox;
mod fixture_session_proof;
mod flush_reanchor;
mod generated_mark_histories;
mod hung_inventory_handover;
mod inbox_custody;
mod inbox_expiry;
mod inbox_read_is_seen;
mod inbox_readability_histories;
mod local_store_maintenance;
mod mark_drain;
mod mark_waits;
mod outbox_timing;
mod proof_availability;
mod receipt_task;
mod repeated_welcome;
mod same_mac;
mod sender_notice_recovery;
mod wake_arrival;
mod wake_handover;
mod wake_receipt_fairness;
mod worker_orphans;
mod worker_turns;
mod write_cutoff_faults;
mod write_outcome_entries;
mod write_selection_deadline;

// SQLite commits on a separate thread. Nextest bounds a stalled case, since
// the number of times this task yields says nothing about commit progress.
async fn wait_for_stored_handoff<State: std::fmt::Debug + PartialEq>(
    description: &str,
    mut read: impl AsyncFnMut() -> State,
    reached: impl Fn(&State) -> bool,
) -> State {
    let mut state = read().await;
    eprintln!("Waiting for {description}. First observed {state:?}");
    while !reached(&state) {
        tokio::task::yield_now().await;
        let next = read().await;
        if next != state {
            eprintln!("Waiting for {description}. State changed to {next:?}");
        }
        state = next;
    }
    state
}
