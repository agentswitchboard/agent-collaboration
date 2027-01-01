#[cfg(test)]
mod delivery;
#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod foreign_organization;
#[cfg(test)]
mod lifecycle;
#[cfg(test)]
mod model;
#[cfg(test)]
mod native_approval_store;
#[cfg(test)]
mod review;
#[cfg(test)]
mod scope;
mod waiting_page_cost;

#[cfg(test)]
mod model_ledger;

#[cfg(test)]
mod approval_atomicity_delivery_recovery;
#[cfg(test)]
mod approval_atomicity_erasure_cleanup;
#[cfg(test)]
mod approval_atomicity_person;
#[cfg(test)]
mod approval_atomicity_raise_stop;
#[cfg(test)]
mod approval_atomicity_session;
#[cfg(test)]
mod approval_crash_cuts;
#[cfg(test)]
mod approval_decision_log_cases;
#[cfg(test)]
#[path = "approval_leases/cost.rs"]
mod approval_lease_cost;
#[cfg(test)]
#[path = "approval_leases/guards.rs"]
mod approval_lease_guards;
#[cfg(test)]
#[path = "approval_leases/history.rs"]
mod approval_lease_history;
#[cfg(test)]
#[path = "approval_leases/upgrade.rs"]
mod approval_lease_upgrade;
#[cfg(test)]
mod approval_retention_boundary;
#[cfg(test)]
mod approval_store_atomicity;
#[cfg(test)]
mod approval_store_cases;
#[cfg(test)]
mod approval_store_guards;
#[cfg(test)]
mod approval_store_retired_run_fence;
#[cfg(test)]
mod approval_store_review_cases;
#[cfg(test)]
mod approval_store_stop_markers;
#[cfg(test)]
mod guard_witness_authority;
#[cfg(test)]
mod guard_witness_cleanup;
#[cfg(test)]
mod guard_witness_compare_and_set;
#[cfg(test)]
mod guard_witness_decision_log;
#[cfg(test)]
mod guard_witness_delivery;
#[cfg(test)]
mod guard_witness_delivery_table;
#[cfg(test)]
mod guard_witness_destinations;
#[cfg(test)]
mod guard_witness_due;
#[cfg(test)]
mod guard_witness_due_table;
#[cfg(test)]
mod guard_witness_erasure;
#[cfg(test)]
mod guard_witness_notices;
#[cfg(test)]
mod guard_witness_pages;
#[cfg(test)]
mod guard_witness_pass_on;
#[cfg(test)]
mod guard_witness_person;
#[cfg(test)]
mod guard_witness_reads;
#[cfg(test)]
mod guard_witness_recovery;
#[cfg(test)]
mod guard_witness_reducer;
#[cfg(test)]
mod guard_witness_routes;
#[cfg(test)]
mod guard_witness_runs;
#[cfg(test)]
mod guard_witness_schema;
#[cfg(test)]
mod guard_witness_session;
#[cfg(test)]
mod guard_witness_session_reads;
#[cfg(test)]
mod guard_witness_sql_capacity;
#[cfg(test)]
mod guard_witness_sql_holder_rows;
#[cfg(test)]
mod guard_witness_sql_lookups;
#[cfg(test)]
mod guard_witness_sql_notices;
#[cfg(test)]
mod guard_witness_sql_pages;
#[cfg(test)]
mod guard_witness_sql_request_writes;
#[cfg(test)]
mod guard_witness_sql_run_writes;
#[cfg(test)]
mod guard_witness_sql_runs;
#[cfg(test)]
mod guard_witness_sql_seed;
#[cfg(test)]
mod guard_witness_tampered;
#[cfg(test)]
mod guard_witness_time;
#[cfg(test)]
mod native_session_approval_fixture;
#[cfg(test)]
mod person_membership_decoding;
#[cfg(test)]
mod tampered_loan;

#[cfg(test)]
mod approval_paged_settlement_proof;
#[cfg(test)]
mod approval_renewal_budget;
#[cfg(test)]
mod legacy_store_upgrade;
#[cfg(test)]
mod parent_visibility_budget;
#[cfg(test)]
mod tool_request_and_upgrade;
