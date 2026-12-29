use super::{NativeSessionView, ProviderSessionState, SessionState, state_tag, view_matches};
#[test]
fn approval_wait_is_both_active_and_loaded() {
    for state in [SessionState::Running, SessionState::Idle] {
        let tag = state_tag(&state, true);
        assert_eq!(tag, ProviderSessionState::RequiresAction);
        assert!(view_matches(NativeSessionView::Active, tag));
        assert!(view_matches(NativeSessionView::Loaded, tag));
    }
    assert_eq!(
        state_tag(&SessionState::Running, false),
        ProviderSessionState::Running
    );
    assert_eq!(
        state_tag(&SessionState::Unloaded, true),
        ProviderSessionState::Unloaded
    );
}
