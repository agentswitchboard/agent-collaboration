//! Tier 2 pure independent-oracle `hegeltest` properties for Mac handover O2 fairness:
//! equal-share probe/offer budgets (`left / waiting` clamped by `latest`), half-mark split
//! between direct and board passes, and pass-to-pass start-cursor rotation (notices/DEL-01, R1/V1).
//!
//! Strictly in-memory (zero SQLite, zero Tokio, zero network). Every oracle function below is
//! written independently from raw integers and sorted vectors without importing production
//! scheduling helpers.
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use hegel::generators as gs;
use router_clock::ClockInstant;
use runtime_primitives::SyncTime;
use workspace_ids::{MachineId, SessionRef};

use super::{halfway, in_pass_order, lookup_share_deadline, share_deadline};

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

/// Independent pure spec oracle for half-visit lookup share at nanosecond precision:
/// `now_ns + (visit_deadline_ns.saturating_sub(now_ns) / 2)`.
fn oracle_lookup_share_deadline_ns(now_elapsed_ns: u128, visit_deadline_ns: u128) -> u64 {
    let left_ns = visit_deadline_ns.saturating_sub(now_elapsed_ns);
    u64::try_from(now_elapsed_ns.saturating_add(left_ns / 2)).unwrap()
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
    let actual_lookup = lookup_share_deadline(now_instant, actual);
    let expected_lookup_ns = oracle_lookup_share_deadline_ns(
        u128::from(now_offset_ms) * 1_000_000,
        u128::from(expected_ns),
    );
    assert_eq!(
        actual_lookup,
        ClockInstant::ZERO.after(Duration::from_nanos(expected_lookup_ns)),
        "lookup_share_deadline must match half-visit oracle"
    );
    assert!(
        actual_lookup <= actual,
        "lookup share must never exceed visit_deadline"
    );
    if u128::from(expected_ns).saturating_sub(u128::from(now_offset_ms) * 1_000_000) >= 2 {
        assert!(
            actual_lookup < actual,
            "a positive visit budget must leave strictly positive time after lookup for delivery"
        );
    }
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

#[test]
fn compound_two_pass_fairness_and_shared_visit_budget_match_independent_oracle() {
    // Compound 300-case Hegel campaign exercising half-mark splits (`halfway`), rotating start
    // cursors (`in_pass_order`), and single `visit_deadline` (`share_deadline`) shared across
    // lookup + ready + offer. Elapsed work per session is bounded strictly by PRODUCTION
    // `share_deadline` (never by the oracle!) and asserted against the independent pure oracle
    // deadline and pass end. All 5 reachability counters directly measure production helper
    // boundary outcomes from the generated Hegel campaign itself and are asserted non-zero after
    // `.run()` completes.
    let clamped_hits = AtomicUsize::new(0);
    let unclamped_multi_equal_share_hits = AtomicUsize::new(0);
    let unclamped_single_full_share_hits = AtomicUsize::new(0);
    let halfway_split_hits = AtomicUsize::new(0);
    let wrap_around_hits = AtomicUsize::new(0);
    let hung_list_leaves_delivery_budget_hits = AtomicUsize::new(0);
    let readable_lists_full_delivery_budget_hits = AtomicUsize::new(0);

    hegel::Hegel::new(|case: hegel::TestCase| {
        let marks = case.draw(gs::integers::<usize>().min_value(1).max_value(4));
        let mut board_cursor: Option<SessionRef> = None;
        let mut oracle_board_cursor: Option<u8> = None;
        let mut direct_cursor: Option<SessionRef> = None;
        let mut oracle_direct_cursor: Option<u8> = None;
        let mut direct_first = true;

        for mark_idx in 0..marks {
            let mark_start_ms = 1_764_000_000_000i64 + i64::try_from(mark_idx).unwrap() * 60_000;
            let mark_end_ms = mark_start_ms + 60_000;
            let mark_start = SyncTime::from_unix_millis(mark_start_ms);
            let mark_end = SyncTime::from_unix_millis(mark_end_ms);

            // Bitmask selection over 6 candidate sessions keeps each Hegel draw compact and shrinkable.
            let direct_mask = case.draw(gs::integers::<u8>().min_value(0).max_value(63));
            let board_mask = case.draw(gs::integers::<u8>().min_value(0).max_value(63));
            let direct_ids: Vec<u8> = (0u8..6)
                .filter(|bit| (direct_mask & (1 << bit)) != 0)
                .collect();
            let board_ids: Vec<u8> = (0u8..6)
                .filter(|bit| (board_mask & (1 << bit)) != 0)
                .collect();

            let both_waiting = !direct_ids.is_empty() && !board_ids.is_empty();
            let first_pass_end = if both_waiting {
                halfway_split_hits.fetch_add(1, Ordering::Relaxed);
                let actual = halfway(mark_start, mark_end);
                let expected =
                    SyncTime::from_unix_millis(oracle_halfway_ms(mark_start_ms, mark_end_ms));
                assert_eq!(actual, expected);
                actual
            } else {
                mark_end
            };
            let second_pass_end = mark_end;

            let direct_map: BTreeMap<_, _> = direct_ids
                .iter()
                .map(|&id| (session_ref(id), vec![id]))
                .collect();
            let actual_direct: Vec<u8> = in_pass_order(direct_map, &mut direct_cursor)
                .into_iter()
                .map(|(_, rows)| rows[0])
                .collect();
            assert_eq!(
                actual_direct,
                oracle_rotate_order(&direct_ids, &mut oracle_direct_cursor)
            );

            let prev_board_start = oracle_board_cursor;
            let board_map: BTreeMap<_, _> = board_ids
                .iter()
                .map(|&id| (session_ref(id), vec![id]))
                .collect();
            let actual_board: Vec<u8> = in_pass_order(board_map, &mut board_cursor)
                .into_iter()
                .map(|(_, rows)| rows[0])
                .collect();
            let expected_board = oracle_rotate_order(&board_ids, &mut oracle_board_cursor);
            assert_eq!(actual_board, expected_board);
            if let (Some(prev), Some(&first)) = (prev_board_start, actual_board.first())
                && first <= prev
            {
                wrap_around_hits.fetch_add(1, Ordering::Relaxed);
            }

            let passes = if direct_first {
                [
                    (&actual_direct, first_pass_end),
                    (&actual_board, second_pass_end),
                ]
            } else {
                [
                    (&actual_board, first_pass_end),
                    (&actual_direct, second_pass_end),
                ]
            };
            let mut cursor_ns = 0u128;
            for (sessions, pass_end_sync) in passes {
                let pass_end_ns = u128::try_from(pass_end_sync.unix_millis() - mark_start_ms)
                    .unwrap()
                    * 1_000_000;
                let count = sessions.len();
                for (visited, _) in sessions.iter().enumerate() {
                    let waiting = count - visited;
                    let latest_delta_ms =
                        case.draw(gs::integers::<u64>().min_value(0).max_value(70_000));
                    let latest_ns =
                        cursor_ns.saturating_add(u128::from(latest_delta_ms) * 1_000_000);
                    let now_inst = ClockInstant::ZERO
                        .after(Duration::from_nanos(u64::try_from(cursor_ns).unwrap()));
                    let end_inst = ClockInstant::ZERO
                        .after(Duration::from_nanos(u64::try_from(pass_end_ns).unwrap()));
                    let latest_inst = ClockInstant::ZERO
                        .after(Duration::from_nanos(u64::try_from(latest_ns).unwrap()));
                    let prod_visit_deadline =
                        share_deadline(now_inst, end_inst, latest_inst, waiting);
                    let oracle_deadline_ns =
                        oracle_share_deadline_ns(cursor_ns, pass_end_ns, latest_ns, waiting);
                    assert_eq!(
                        prod_visit_deadline,
                        ClockInstant::ZERO.after(Duration::from_nanos(oracle_deadline_ns))
                    );

                    let unclamped_ns = u128::from(oracle_share_deadline_ns(
                        cursor_ns,
                        pass_end_ns,
                        u128::MAX,
                        waiting,
                    ));
                    if latest_ns < unclamped_ns {
                        clamped_hits.fetch_add(1, Ordering::Relaxed);
                    } else if waiting == 1 && pass_end_ns > cursor_ns {
                        unclamped_single_full_share_hits.fetch_add(1, Ordering::Relaxed);
                    } else if waiting >= 2 && unclamped_ns > cursor_ns {
                        unclamped_multi_equal_share_hits.fetch_add(1, Ordering::Relaxed);
                    }

                    let prod_avail_ns = prod_visit_deadline
                        .saturating_duration_since(now_inst)
                        .as_nanos();
                    let prod_lookup_deadline = lookup_share_deadline(now_inst, prod_visit_deadline);
                    let oracle_lookup_ns =
                        oracle_lookup_share_deadline_ns(cursor_ns, u128::from(oracle_deadline_ns));
                    assert_eq!(
                        prod_lookup_deadline,
                        ClockInstant::ZERO.after(Duration::from_nanos(oracle_lookup_ns)),
                        "production lookup_share_deadline must match independent half-visit oracle"
                    );
                    let one_list_hangs = case.draw(gs::booleans());
                    let lookup_spent_ns = if one_list_hangs {
                        let lookup_budget_ns = prod_lookup_deadline
                            .saturating_duration_since(now_inst)
                            .as_nanos();
                        let delivery_left_ns = prod_visit_deadline
                            .saturating_duration_since(prod_lookup_deadline)
                            .as_nanos();
                        assert!(
                            delivery_left_ns >= lookup_budget_ns,
                            "a hung list must never consume more than half the visit budget"
                        );
                        if prod_avail_ns >= 2 {
                            assert!(
                                delivery_left_ns > 0,
                                "a hung list must leave strictly positive delivery budget"
                            );
                            hung_list_leaves_delivery_budget_hits.fetch_add(1, Ordering::Relaxed);
                        }
                        lookup_budget_ns
                    } else {
                        if prod_avail_ns > 0 {
                            readable_lists_full_delivery_budget_hits
                                .fetch_add(1, Ordering::Relaxed);
                        }
                        0
                    };
                    let raw_ready_ns =
                        u128::from(case.draw(gs::integers::<u64>().min_value(0).max_value(40_000)))
                            * 1_000_000;
                    let raw_offer_ns =
                        u128::from(case.draw(gs::integers::<u64>().min_value(0).max_value(40_000)))
                            * 1_000_000;
                    // Bound elapsed work solely by the PRODUCTION deadline, then verify against the
                    // independent oracle deadline and pass end.
                    let actual_spent_ns = lookup_spent_ns
                        .saturating_add(raw_ready_ns)
                        .saturating_add(raw_offer_ns)
                        .min(prod_avail_ns);
                    cursor_ns = cursor_ns.saturating_add(actual_spent_ns);
                    assert!(
                        cursor_ns <= u128::from(oracle_deadline_ns),
                        "production share_deadline allowed visit past independent oracle deadline"
                    );
                    assert!(
                        cursor_ns <= pass_end_ns,
                        "production share_deadline allowed visit past pass end"
                    );
                }
            }
            direct_first = !direct_first;
        }
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();

    // Reachability proof directly from the 300-case generated Hegel campaign itself:
    assert!(
        clamped_hits.load(Ordering::Relaxed) > 0,
        "generated Hegel campaign must reach strict latest < share clamping"
    );
    assert!(
        unclamped_multi_equal_share_hits.load(Ordering::Relaxed) > 0,
        "generated Hegel campaign must reach unclamped waiting >= 2 positive equal-share splitting"
    );
    assert!(
        unclamped_single_full_share_hits.load(Ordering::Relaxed) > 0,
        "generated Hegel campaign must reach unclamped waiting == 1 positive full-share budget"
    );
    assert!(
        halfway_split_hits.load(Ordering::Relaxed) > 0,
        "generated Hegel campaign must reach production halfway() mark splits"
    );
    assert!(
        wrap_around_hits.load(Ordering::Relaxed) > 0,
        "generated Hegel campaign must reach production in_pass_order() wrap-around rotation"
    );
    assert!(
        hung_list_leaves_delivery_budget_hits.load(Ordering::Relaxed) > 0,
        "generated Hegel campaign must reach hung-list lookup leaving strictly positive delivery budget"
    );
    assert!(
        readable_lists_full_delivery_budget_hits.load(Ordering::Relaxed) > 0,
        "generated Hegel campaign must reach readable-lists full delivery budget"
    );
}
