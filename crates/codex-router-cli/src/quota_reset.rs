//! CLI-only reset harness composition.
#[cfg(feature = "quota-reset-test-harness")]
mod quota_reset_loopback_harness;
#[cfg(feature = "quota-reset-test-harness")]
pub(crate) use quota_reset_loopback_harness::run_quota_reset_test_harness_with_io;

/// Runs the compiled quota-reset PTY harness entry without environment telemetry.
///
/// The installed `codex-router` binary does not reference this feature-gated entry point.
#[cfg(feature = "quota-reset-test-harness")]
#[doc(hidden)]
pub async fn run_quota_reset_test_harness() -> i32 {
    use super::{CliContext, install_tls_provider_or_refuse_start};
    use std::io::Write;
    if let Err(exit_code) = install_tls_provider_or_refuse_start() {
        return exit_code;
    }
    let args = std::env::args_os();
    let context = CliContext::new(Vec::new());
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    if let Err(error) =
        run_quota_reset_test_harness_with_io(args, &context, &mut stdout, &mut stderr).await
    {
        let _ = writeln!(stderr, "{error}");
        return 2;
    }
    0
}
