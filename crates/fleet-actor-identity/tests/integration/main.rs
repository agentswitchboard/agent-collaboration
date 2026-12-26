#![cfg(not(target_arch = "wasm32"))]

#[cfg(test)]
mod central_create_grant_fencing;
#[cfg(test)]
mod enrollment_endings;
#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod lifecycle;
#[cfg(test)]
mod owner_create_membership_decoding;
#[cfg(test)]
mod owner_create_witness;
#[cfg(test)]
mod owner_revoke;
#[cfg(test)]
mod query_budgets;
#[cfg(test)]
mod register_admission;
#[cfg(test)]
mod session_list;
#[cfg(test)]
mod session_proof_admission;
#[cfg(test)]
mod session_requests;
#[cfg(test)]
mod session_titles;
#[cfg(test)]
mod settlement_edges;
#[cfg(test)]
mod storage_guards;

#[cfg(test)]
mod statement_observer;

#[cfg(test)]
mod saved_session_states;
