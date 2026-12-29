//! Shared Central fixtures for both central hosts' test suites.
#![forbid(unsafe_code)]
pub mod alarm_input_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod approval_authority_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod approval_cleanup_fairness;
#[cfg(all(
    feature = "session-link-test-support",
    feature = "signin-test-support",
    not(target_arch = "wasm32")
))]
pub mod approval_dispatch_rollback;
#[cfg(feature = "session-link-test-support")]
pub mod approval_erasure_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod approval_link_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod approval_machine_provenance_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod approval_provider_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod approval_seed;
#[cfg(all(
    feature = "signin-test-support",
    feature = "session-link-test-support",
    not(target_arch = "wasm32")
))]
pub mod approval_uncapped_scale_scenarios;
#[cfg(all(
    feature = "signin-test-support",
    feature = "session-link-test-support",
    not(target_arch = "wasm32")
))]
pub mod approval_uncapped_scenarios;
#[cfg(feature = "crypto-port-vectors")]
pub mod crypto_port_known_answers;
#[cfg(feature = "crypto-port-vectors")]
pub mod crypto_port_vectors;
#[cfg(feature = "session-link-test-support")]
pub mod d99_keep_warm_amendment_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod d99_keep_warm_rpc_scenarios;
pub mod due_drain_scenarios;
#[cfg(all(
    feature = "signin-test-support",
    feature = "session-link-test-support",
    not(target_arch = "wasm32")
))]
pub mod harness_accounts_scenarios;
mod machine_allowance_fixture;
#[cfg(feature = "signin-test-support")]
pub mod mail_message_columns;
#[cfg(feature = "session-link-test-support")]
pub mod message_wait_rpc_scenarios;
#[cfg(all(feature = "session-link-test-support", not(target_arch = "wasm32")))]
pub mod notice_recovery;
pub mod open_notice_fixtures;
#[cfg(feature = "session-link-test-support")]
pub mod parent_approval_scenarios;
#[cfg(all(
    feature = "signin-test-support",
    feature = "session-link-test-support",
    not(target_arch = "wasm32")
))]
pub mod portable_session_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod remote_create_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod router_managed_auto_join;
#[cfg(feature = "session-link-test-support")]
pub mod s4a_wake_rpc_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod s4b_schedule_rpc_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod session_actor_history_scenario;
#[cfg(feature = "session-link-test-support")]
pub mod session_admission_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod session_approval_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod session_link_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod session_recipient_timer_scenarios;
#[cfg(feature = "session-link-test-support")]
pub mod session_send_end_scenario;
#[cfg(feature = "session-link-test-support")]
pub mod thread_post_join_scenarios;
#[cfg(feature = "crypto-port-vectors")]
pub mod ticket_v1_conformance;
#[cfg(feature = "session-link-test-support")]
pub mod wake_delivery_scenarios;
#[cfg(all(
    feature = "signin-test-support",
    feature = "session-link-test-support",
    not(target_arch = "wasm32")
))]
pub mod workspace_bot_session_scenario;
#[cfg(feature = "session-link-test-support")]
pub mod workspace_enrichment_scenario;
pub use machine_allowance_fixture::REPLACE_FIXTURE_ALLOWANCES_SQL;
#[cfg(all(feature = "signin-test-support", not(target_arch = "wasm32")))]
pub mod signin_fixtures;
#[cfg(feature = "signin-test-support")]
pub mod workspace_membership_schema_fixture;
#[cfg(all(
    feature = "signin-test-support",
    feature = "session-link-test-support",
    not(target_arch = "wasm32")
))]
pub mod workspace_membership_upgrade_scenario;
#[cfg(feature = "signin-test-support")]
pub mod workspace_schema_fixture;

/// The error-boxing result every shared fixture and host scenario returns.
pub type ConformanceResult<TValue> = Result<TValue, Box<dyn std::error::Error + Send + Sync>>;

#[cfg(feature = "session-link-test-support")]
pub mod machine_link_boundary;

#[cfg(feature = "session-link-test-support")]
pub mod fixture_link_reader;
