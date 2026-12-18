#[test]
fn unsupported_platform_fails_closed() {
    use super::{PeerAuthError::UnsupportedPlatform, current_user_home};
    assert!(matches!(current_user_home(), Err(UnsupportedPlatform)));
}
