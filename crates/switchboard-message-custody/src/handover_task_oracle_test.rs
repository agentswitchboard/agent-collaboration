//! Tier 2 pure independent-oracle `hegeltest` properties for Mac handover O2 fairness:
//! equal-share probe/offer budgets (`left / waiting` clamped by `latest`), half-mark split
//! between direct and board passes, and pass-to-pass start-cursor rotation (notices/DEL-01, R1/V1).
//!
//! Strictly in-memory (zero SQLite, zero Tokio, zero network). Every oracle function below is
//! written independently from raw integers and sorted vectors without importing production
//! scheduling helpers.
use std::{collections::BTreeMap, time::Duration};

use hegel::generators as gs;
use router_clock::ClockInstant;
use runtime_primitives::SyncTime;
use workspace_ids::{MachineId, SessionRef};

use super::{halfway, in_pass_order, share_deadline};

fn machine() -> MachineId {
    "019f0000-0000-7000-8000-0000000000bb".parse().unwrap()
}

fn session_ref(index: u8) -> SessionRef {
    SessionRef {
        machine_id: machine(),
        session_id: format!("session-{index:02}").try_into().unwrap(),
    }
}

/// Independent pure spec oracle for `share_deadline` at nanosecond precision:
/// `min(now_ns + (end_ns.saturating_sub(now_ns) / max(waiting, 1)), latest_ns)`.
fn oracle_share_deadline_ns(
    now_elapsed_ns: u128,
    end_elapsed_ns: u128,
    latest_elapsed_ns: u128,
    waiting: usize,
) -> u64 {
    let left_ns = end_elapsed_ns.saturating_sub(now_elapsed_ns);
    let denom = u128::try_from(waiting.max(1)).unwrap_or(u128::MAX);
    let share_ns = left_ns / denom;
    let clamped = now_elapsed_ns
        .saturating_add(share_ns)
        .min(latest_elapsed_ns);
    u64::try_from(clamped).unwrap()
}

/// Independent pure spec oracle for half-mark split between direct and board passes.
fn oracle_halfway_ms(now_ms: i64, following_ms: i64) -> i64 {
    now_ms.saturating_add(following_ms.saturating_sub(now_ms) / 2)
}

/// Independent pure spec oracle for pass-to-pass cursor rotation over a sorted set of waiting
/// sessions: start at the smallest waiting session strictly greater than `prev_start`, wrapping
/// around to the smallest waiting session when none is greater.
fn oracle_rotate_order(waiting_sorted: &[u8], prev_start: &mut Option<u8>) -> Vec<u8> {
    if waiting_sorted.is_empty() {
        return Vec::new();
    }
    let start_idx = match *prev_start {
        None => 0,
        Some(prev) => waiting_sorted.iter().position(|&id| id > prev).unwrap_or(0),
    };
    let mut rotated = Vec::with_capacity(waiting_sorted.len());
    rotated.extend_from_slice(&waiting_sorted[start_idx..]);
    rotated.extend_from_slice(&waiting_sorted[..start_idx]);
    *prev_start = Some(rotated[0]);
    rotated
}

#[hegel::test(test_cases = 300)]
fn probe_share_and_halfway_budgets_match_independent_spec_oracle(case: hegel::TestCase) {
    let now_offset_ms = case.draw(gs::integers::<u64>().min_value(0).max_value(59_999));
    let pass_len_ms = case.draw(gs::integers::<u64>().min_value(1).max_value(60_000));
    let end_offset_ms = now_offset_ms.saturating_add(pass_len_ms);
    let latest_offset_ms = case.draw(
        gs::integers::<u64>()
            .min_value(now_offset_ms)
            .max_value(end_offset_ms.saturating_add(10_000)),
    );
    let waiting = case.draw(gs::integers::<usize>().min_value(1).max_value(16));

    let now_instant = ClockInstant::ZERO.after(Duration::from_millis(now_offset_ms));
    let end_instant = ClockInstant::ZERO.after(Duration::from_millis(end_offset_ms));
    let latest_instant = ClockInstant::ZERO.after(Duration::from_millis(latest_offset_ms));

    // Production equal-share deadline vs independent oracle.
    let actual = share_deadline(now_instant, end_instant, latest_instant, waiting);
    let expected_ns = oracle_share_deadline_ns(
        u128::from(now_offset_ms) * 1_000_000,
        u128::from(end_offset_ms) * 1_000_000,
        u128::from(latest_offset_ms) * 1_000_000,
        waiting,
    );
    assert_eq!(
        actual,
        ClockInstant::ZERO.after(Duration::from_nanos(expected_ns)),
        "share_deadline must match exact equal-share oracle"
    );
    assert!(actual <= latest_instant, "share must never exceed latest");
    assert!(actual <= end_instant, "share must never exceed pass end");
    if waiting >= 2 && pass_len_ms >= u64::try_from(waiting).unwrap() {
        assert!(
            actual < end_instant,
            "with waiting >= 2 and room left, one session's share must leave strictly positive time for remaining sessions"
        );
    }

    // Production half-mark split vs independent oracle.
    let base_ms: i64 = 1_764_000_000_000;
    let now_sync = SyncTime::from_unix_millis(base_ms + i64::try_from(now_offset_ms).unwrap());
    let end_sync = SyncTime::from_unix_millis(base_ms + i64::try_from(end_offset_ms).unwrap());
    let actual_half = halfway(now_sync, end_sync);
    let expected_half = SyncTime::from_unix_millis(oracle_halfway_ms(
        now_sync.unix_millis(),
        end_sync.unix_millis(),
    ));
    assert_eq!(actual_half, expected_half);
    assert!(actual_half >= now_sync && actual_half <= end_sync);
}

#[hegel::test(test_cases = 300)]
fn cursor_rotation_across_dynamic_passes_matches_independent_spec_oracle(case: hegel::TestCase) {
    let passes = case.draw(gs::integers::<usize>().min_value(1).max_value(14));
    let mut prod_cursor: Option<SessionRef> = None;
    let mut oracle_cursor: Option<u8> = None;

    for _ in 0..passes {
        let count = case.draw(gs::integers::<usize>().min_value(0).max_value(10));
        let mut waiting_ids = Vec::new();
        for _ in 0..count {
            let id = case.draw(gs::integers::<u8>().min_value(0).max_value(15));
            if !waiting_ids.contains(&id) {
                waiting_ids.push(id);
            }
        }
        waiting_ids.sort_unstable();

        let mut map = BTreeMap::new();
        for &id in &waiting_ids {
            map.insert(session_ref(id), vec![id]);
        }
        let actual: Vec<u8> = in_pass_order(map, &mut prod_cursor)
            .into_iter()
            .map(|(_, rows)| rows[0])
            .collect();
        let expected = oracle_rotate_order(&waiting_ids, &mut oracle_cursor);

        assert_eq!(
            actual, expected,
            "pass rotation must match independent sorted-ring oracle"
        );
        let mut dedup = actual.clone();
        dedup.sort_unstable();
        assert_eq!(dedup, waiting_ids);
    }

    // Fixed-set starvation-freedom check: with N sessions across 2*N passes, every session
    // leads at index 0 exactly twice.
    let n = case.draw(gs::integers::<u8>().min_value(1).max_value(8));
    let mut fixed_cursor: Option<SessionRef> = None;
    let mut lead_counts = vec![0usize; usize::from(n)];
    for _ in 0..(usize::from(n) * 2) {
        let mut map = BTreeMap::new();
        for id in 0..n {
            map.insert(session_ref(id), vec![id]);
        }
        let order = in_pass_order(map, &mut fixed_cursor);
        lead_counts[usize::from(order[0].1[0])] += 1;
    }
    assert!(
        lead_counts.iter().all(|&count| count == 2),
        "every session must lead equally across full cycles: {lead_counts:?}"
    );
}
