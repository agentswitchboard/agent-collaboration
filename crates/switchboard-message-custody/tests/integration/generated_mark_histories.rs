//! Generated timelines exercise the custody worker, SQLite and the admitted lane boundary.
//!
//! One property per history family, each drawing its own input in that family's domain, so a
//! failure names the family and shrinks inside it. Every generated input runs one real SQLite
//! history; the explicit case pins each family's smallest input.

use hegel::{TestCase, generators};

use super::{
    claim_ack_drain::check_empty_retry_before_claim_recovery,
    claim_recovery::check_subsequent_claim_recovery,
    mark_drain::{
        check_closed_claim, check_rebased_admission, check_untouched_intake,
        check_waiting_read_fault,
    },
    repeated_welcome::check_repeated_welcome,
    write_cutoff_faults::{
        check_active_cutoff_fault, check_cutoff_during_orphan_probe, check_hidden_member_cutoff,
        check_worker_waiting_cutoff,
    },
};

/// A fresh runtime for one history; each family runs four generated histories.
fn history_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

#[hegel::test(test_cases = 4)]
#[hegel::explicit_test_case(before_cutoff_ms = 1_u64)]
fn generated_hidden_member_cutoff_histories_keep_the_cutoff(case: TestCase) {
    let before_cutoff_ms = case.draw(generators::integers::<u64>().min_value(1).max_value(900));
    history_runtime()
        .unwrap()
        .block_on(check_hidden_member_cutoff(before_cutoff_ms));
}

#[hegel::test(test_cases = 4)]
#[hegel::explicit_test_case(gap_ms = 2_u32)]
fn generated_active_cutoff_fault_histories_keep_the_cutoff(case: TestCase) {
    let gap_ms = case.draw(generators::integers::<u32>().min_value(2).max_value(1_000));
    history_runtime()
        .unwrap()
        .block_on(check_active_cutoff_fault(gap_ms));
}

#[hegel::test(test_cases = 4)]
#[hegel::explicit_test_case(count = 1_u16)]
fn generated_untouched_intake_histories_keep_their_receipts(case: TestCase) {
    let count = case.draw(generators::integers::<u16>().min_value(1).max_value(8));
    history_runtime()
        .unwrap()
        .block_on(check_untouched_intake(count));
}

#[hegel::test(test_cases = 4)]
#[hegel::explicit_test_case(count = 65_u16)]
fn generated_waiting_read_fault_histories_keep_their_receipts(case: TestCase) {
    let count = case.draw(generators::integers::<u16>().min_value(65).max_value(69));
    history_runtime()
        .unwrap()
        .block_on(check_waiting_read_fault(count));
}

#[hegel::test(test_cases = 4)]
#[hegel::explicit_test_case(count = 65_u16)]
fn generated_rebased_admission_histories_keep_request_identity(case: TestCase) {
    let count = case.draw(generators::integers::<u16>().min_value(65).max_value(69));
    history_runtime()
        .unwrap()
        .block_on(check_rebased_admission(count));
}

#[hegel::test(test_cases = 4)]
#[hegel::explicit_test_case(first_cutoff_gap_ms = 1_100_i64)]
fn generated_empty_retry_histories_recover_the_claim(case: TestCase) {
    let first_cutoff_gap_ms = case.draw(
        generators::integers::<i64>()
            .min_value(1_100)
            .max_value(2_999),
    );
    history_runtime()
        .unwrap()
        .block_on(check_empty_retry_before_claim_recovery(first_cutoff_gap_ms));
}

#[hegel::test(test_cases = 4)]
#[hegel::explicit_test_case(older_suffix = 1_u16)]
fn generated_repeated_welcome_histories_without_the_named_mark_keep_receipts(case: TestCase) {
    let older_suffix = case.draw(generators::integers::<u16>().min_value(1).max_value(4));
    history_runtime()
        .unwrap()
        .block_on(check_repeated_welcome(false, older_suffix));
}

#[hegel::test(test_cases = 4)]
#[hegel::explicit_test_case(older_suffix = 1_u16)]
fn generated_repeated_welcome_histories_visiting_the_named_mark_keep_receipts(case: TestCase) {
    let older_suffix = case.draw(generators::integers::<u16>().min_value(1).max_value(4));
    history_runtime()
        .unwrap()
        .block_on(check_repeated_welcome(true, older_suffix));
}

#[hegel::test(test_cases = 4)]
#[hegel::explicit_test_case(gap_ms = 1_u32)]
fn generated_worker_waiting_cutoff_histories_keep_the_cutoff(case: TestCase) {
    let gap_ms = case.draw(generators::integers::<u32>().min_value(1).max_value(1_000));
    history_runtime()
        .unwrap()
        .block_on(check_worker_waiting_cutoff(gap_ms));
}

#[hegel::test(test_cases = 4)]
#[hegel::explicit_test_case(gap_ms = 1_u32)]
fn generated_orphan_probe_cutoff_histories_keep_the_cutoff(case: TestCase) {
    let gap_ms = case.draw(generators::integers::<u32>().min_value(1).max_value(1_000));
    history_runtime()
        .unwrap()
        .block_on(check_cutoff_during_orphan_probe(gap_ms));
}

#[hegel::test(test_cases = 4)]
#[hegel::explicit_test_case(after_close_ms = 0_u64)]
fn generated_closed_claim_histories_keep_their_receipts(case: TestCase) {
    let after_close_ms = case.draw(generators::integers::<u64>().min_value(0).max_value(20));
    history_runtime()
        .unwrap()
        .block_on(check_closed_claim(after_close_ms));
}

#[hegel::test(test_cases = 4)]
#[hegel::explicit_test_case(count = 65_u16)]
fn generated_subsequent_claim_recovery_histories_keep_request_identity(case: TestCase) {
    let count = case.draw(generators::integers::<u16>().min_value(65).max_value(69));
    history_runtime()
        .unwrap()
        .block_on(check_subsequent_claim_recovery(count));
}
