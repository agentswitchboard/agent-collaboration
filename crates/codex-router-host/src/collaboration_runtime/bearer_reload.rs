/// Startup reload of admitted sessions' tokens runs before the MCP endpoints serve. A
/// missing or refused token file leaves its session usable over MCP; the operator re-admits
/// to repair its command line.
/// A store that cannot be read leaves every interactive proof refused (fail closed) until an
/// admission reloads successfully; the Host keeps serving managed sessions meanwhile.
pub(in super::super) fn log_bearer_reload(
    reloaded: Result<
        switchboard_session_registration::BearerReloadReport,
        switchboard_session_registration::InteractiveAdmissionFailure,
    >,
) {
    match reloaded {
        Ok(report) => {
            if report.rebound > 0 || report.missing > 0 {
                tracing::info!(
                    rebound = report.rebound,
                    missing = report.missing,
                    outside_active_enrollment = report.outside_active_enrollment,
                    "re-bound admitted interactive session tokens"
                );
            }
            for (_, refusal) in report.refused {
                tracing::warn!(%refusal, next_step = refusal.next_step(), "an admitted session's token file was refused; its MCP tools work, its command line stays refused");
            }
        }
        Err(error) => {
            tracing::error!(
                %error,
                "admitted interactive sessions could not be read from credentials.sqlite; every admitted session's proof stays refused until the next successful reload"
            );
        }
    }
}
