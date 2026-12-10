//! A hub session's log key: the one written form and its inverse.

use hegel::generators as gs;

use super::SessionLogKey;

#[test]
fn a_hub_session_key_is_service_endpoint_and_session() {
    let key = SessionLogKey::for_hub_session("service", "claude-local", "session-1");
    assert_eq!(key.as_str(), "service/claude-local/session-1");
    assert_eq!(
        key.hub_session(),
        Some(("service", "claude-local", "session-1"))
    );
    for not_a_hub_key in [
        "",
        "service",
        "service/endpoint",
        "/endpoint/session",
        "service//s",
    ] {
        assert_eq!(
            SessionLogKey::new(not_a_hub_key).hub_session(),
            None,
            "{not_a_hub_key}"
        );
    }
}

/// Any agent session id, slashes included, comes back as it went in.
#[test]
fn hegel_a_hub_session_key_reads_back_its_parts() {
    hegel::Hegel::new(|case: hegel::TestCase| {
        let session_id = case.draw(gs::text().min_size(1).max_size(64));
        let key = SessionLogKey::for_hub_session("svc", "endpoint-id", &session_id);
        assert_eq!(
            key.hub_session(),
            Some(("svc", "endpoint-id", session_id.as_str()))
        );
    })
    .settings(hegel::Settings::new().test_cases(200))
    .run();
}
