use super::*;
#[test]
fn unknown_endpoint_cannot_bypass_mode_preflight() {
    for (endpoint, mode, blocked) in [
        ("claude-local", "plan", false),
        ("claude-local", "bypassPermissions", true),
        ("custom-claude", "bypassPermissions", true),
        ("custom-claude", "plan", true),
    ] {
        assert_eq!(
            mode_needs_approval(
                &SessionLogKey::for_hub_session("service", endpoint, "session"),
                mode
            ),
            blocked
        );
    }
    assert!(mode_needs_approval(&SessionLogKey::new("bad"), "auto"));
}
