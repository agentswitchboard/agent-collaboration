use super::{
    CommandRefusalCode, ForkOutcome, SessionLogKey, fork_dispatch::resolve_cut, mode_needs_approval,
};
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

#[test]
fn cut_never_defaults_to_whole_chat() {
    assert!(matches!(
        resolve_cut(false, Some("message".into())),
        Err(ForkOutcome::Unsupported)
    ));
    assert!(matches!(
        resolve_cut(true, None),
        Err(ForkOutcome::Refused(CommandRefusalCode::ForkRefused))
    ));
}
