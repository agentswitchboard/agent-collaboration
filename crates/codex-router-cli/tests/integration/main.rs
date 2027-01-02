//! Original test roots retain their case namespaces.

#[cfg(all(target_os = "macos", debug_assertions))]
mod debug_signing;

mod account_removal_cli;
mod claude_clients_debug_acceptance;
#[cfg(unix)]
mod claude_sdk_doctor;
mod cli_log_policy;
mod compiled_cli_host_acceptance;
mod compiled_cli_host_stop;
mod debug_host_isolation;
mod debug_plaintext_cli;
#[cfg(unix)]
mod enrollment_cli;
mod harness_account;
mod proxy_overload_passthrough;
mod responses_account_recovery;
mod tls_provider_startup;

#[cfg(unix)]
mod central_serve;
#[cfg(unix)]
mod central_workspace_membership_cli;
