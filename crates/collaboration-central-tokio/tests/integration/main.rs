//! One namespace per original central runtime test root.

#[cfg(all(feature = "test-support", unix))]
mod organization_signin;

#[cfg(test)]
#[cfg(feature = "test-support")]
mod alarm_publication_order;
#[cfg(test)]
#[cfg(feature = "test-support")]
mod central_object_batches;
mod engine_alarm_schema;
#[cfg(test)]
#[cfg(feature = "test-support")]
mod harness_accounts;
#[cfg(test)]
#[cfg(feature = "test-support")]
mod kek_ledger_v6;
#[cfg(test)]
#[cfg(feature = "test-support")]
mod request_pause_seam;
#[cfg(test)]
#[cfg(feature = "test-support")]
mod runtime_crypto_ports;
#[cfg(test)]
#[cfg(feature = "test-support")]
mod sealed_storage_v5;
#[cfg(test)]
#[cfg(feature = "test-support")]
mod sealed_storage_v5_cache_f2;
#[cfg(test)]
#[cfg(feature = "test-support")]
mod storage_support;
#[cfg(test)]
#[cfg(feature = "test-support")]
mod ticket_custody_stateful_pbt;
#[cfg(test)]
#[cfg(feature = "test-support")]
mod ticket_key_lifecycle_v7;
#[cfg(test)]
#[cfg(feature = "test-support")]
mod workspace_store_calls;

#[cfg(test)]
#[cfg(feature = "test-support")]
mod workspace_requests;

#[cfg(feature = "test-support")]
mod workspace_link;
