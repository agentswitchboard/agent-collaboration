//! Test support helpers for codex-router.
//!
//! The modules that run or stand in for Router parts need the Router crates and are behind the
//! default `router-fixtures` feature; `node_taps` and the plain fixtures need none of them.

pub mod global_claude_fixture;
#[cfg(feature = "router-fixtures")]
pub mod installed_codex;
pub mod mock_upstream;
pub mod native_app_server;
pub mod node_taps;
#[cfg(test)]
mod owned_cli_process;
#[cfg(feature = "router-fixtures")]
pub mod owned_peer_fixture;
pub mod reply_ledger;
#[cfg(feature = "router-fixtures")]
pub mod route_native;
#[cfg(feature = "router-fixtures")]
pub mod router_health;
#[cfg(all(test, feature = "router-fixtures"))]
mod scenario_finalization;
pub mod signal_recording;
pub mod stand_in_model;
pub mod transcript;

/// Shared error boundary for Router and peer test fixtures.
pub type FixtureResult<Value = ()> = Result<Value, Box<dyn std::error::Error + Send + Sync>>;

/// Returns this crate's package name.
#[must_use]
pub const fn package_name() -> &'static str {
    "codex-router-test-support"
}

#[cfg(test)]
mod tests {
    use super::package_name;
    use crate::mock_upstream::MockUpstreamTranscript;
    use crate::transcript::TranscriptRequest;

    #[test]
    fn reports_package_name() {
        assert_eq!(package_name(), "codex-router-test-support");
    }

    #[test]
    fn mock_upstream_records_transcript_without_interpreting_body() {
        let mut upstream = MockUpstreamTranscript::default();
        let request = TranscriptRequest::new(
            "POST",
            "/v1/responses",
            br#"{"unknown_codex_field":true}"#.to_vec(),
        );

        upstream.record(request.clone());

        assert_eq!(upstream.requests(), &[request]);
    }
}
