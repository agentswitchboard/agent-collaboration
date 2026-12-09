//! The CLI's library entries install the post-quantum TLS provider before they
//! do anything, refuse to start over a provider they did not install, and let a
//! second entry in the same process start normally.
//!
//! nextest runs each test in its own process, so each starts with no provider.

use std::ffi::OsString;

use codex_router_cli::{CliContext, CliError, run_with_io, run_with_io_async};
use rustls::crypto::{CryptoProvider, aws_lc_rs};

fn version_args() -> Vec<OsString> {
    vec!["codex-router".into(), "--version".into()]
}

/// An aws-lc-rs provider that even offers the hybrid group, installed by
/// something other than the CLI's owner.
fn install_foreign_provider() {
    let installed = CryptoProvider {
        cipher_suites: vec![aws_lc_rs::cipher_suite::TLS13_AES_128_GCM_SHA256],
        ..aws_lc_rs::default_provider()
    }
    .install_default();
    assert!(installed.is_ok(), "the foreign provider installs first");
}

#[test]
fn the_sync_entry_refuses_a_foreign_provider_before_running_any_command() {
    install_foreign_provider();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();

    let result = run_with_io(
        version_args(),
        &CliContext::new(Vec::new()),
        &mut stdout,
        &mut stderr,
    );

    assert!(
        matches!(result, Err(CliError::TlsProvider(_))),
        "{result:?}"
    );
    assert!(
        stdout.is_empty(),
        "no command may run: {}",
        String::from_utf8_lossy(&stdout)
    );
    assert_eq!(
        result.map_err(|error| error.to_string()).err().as_deref(),
        Some(
            "a TLS crypto provider was installed before the post-quantum TLS owner ran; refusing to start"
        )
    );
}

#[tokio::test]
async fn the_async_entry_refuses_a_foreign_provider_before_running_any_command() {
    install_foreign_provider();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();

    let result = run_with_io_async(
        version_args(),
        &CliContext::new(Vec::new()),
        &mut stdout,
        &mut stderr,
    )
    .await;

    assert!(
        matches!(result, Err(CliError::TlsProvider(_))),
        "{result:?}"
    );
    assert!(
        stdout.is_empty(),
        "no command may run: {}",
        String::from_utf8_lossy(&stdout)
    );
}

#[tokio::test]
async fn a_second_entry_in_the_same_process_starts_normally() {
    let context = CliContext::new(Vec::new());
    let mut first = Vec::new();
    run_with_io(version_args(), &context, &mut first, &mut Vec::new()).expect("first entry");
    let installed = CryptoProvider::get_default()
        .expect("the first entry installed")
        .clone();

    let mut second = Vec::new();
    run_with_io_async(version_args(), &context, &mut second, &mut Vec::new())
        .await
        .expect("second entry");

    let expected = format!("codex-router {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(String::from_utf8_lossy(&first), expected);
    assert_eq!(String::from_utf8_lossy(&second), expected);
    let still_installed = CryptoProvider::get_default().expect("installed").clone();
    assert!(std::sync::Arc::ptr_eq(&installed, &still_installed));
    let groups: Vec<_> = installed
        .kx_groups
        .iter()
        .map(|group| group.name())
        .collect();
    assert_eq!(groups.first(), Some(&rustls::NamedGroup::X25519MLKEM768));
}
