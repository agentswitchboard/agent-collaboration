//! Shared source fixtures; enabled only by test consumers.
pub mod complete_source_reader;
pub mod fake_api_support;
pub mod recorded_api_listener;
pub mod source_api_fixture;
pub mod source_fault_fixture;

/// Installs the TLS provider every process entry installs before any client;
/// the inventory's HTTP clients cannot be built without it.
///
/// # Errors
///
/// Returns the conflict when another provider was installed first.
pub fn install_tls_provider() -> Result<(), switchboard_outbound_tls::PreinstalledProviderConflict>
{
    switchboard_outbound_tls::install_post_quantum_tls_provider()
}
