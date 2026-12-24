use super::{OnboardingMethod, valid_handoff_authorization_uri};

#[test]
fn only_browser_code_paste_accepts_a_sign_in_address() {
    use OnboardingMethod::{BrowserCodePaste, DeviceCode, NativeApiKey, SetupToken};

    let query = "https://Sign-In.example:443/authorize?state=%2f&code_challenge=abc";
    let prefix = "https://example.test/";
    let limit = format!("{prefix}{}", "a".repeat(4096 - prefix.len()));
    let over = format!("{limit}x");
    for (uri, valid) in [
        (query, true),
        (limit.as_str(), true),
        ("", false),
        ("http://example.test", false),
        ("HTTPS://example.test", false),
        ("https://?query", false),
        ("https://user@example.test", false),
        ("https://:password@example.test", false),
        ("https://example.test/#fragment", false),
        ("https://example.test/a b", false),
        ("https://example.test/a\tb", false),
        ("https://example.test/a\nb", false),
        ("https://example.test/é", false),
        (over.as_str(), false),
    ] {
        assert_eq!(
            valid_handoff_authorization_uri(BrowserCodePaste, Some(uri)),
            valid,
            "{uri:?}"
        );
    }
    assert!(!valid_handoff_authorization_uri(BrowserCodePaste, None));
    for method in [SetupToken, NativeApiKey] {
        assert!(valid_handoff_authorization_uri(method, None));
        assert!(!valid_handoff_authorization_uri(method, Some(query)));
    }
    assert!(!valid_handoff_authorization_uri(DeviceCode, None));
    assert!(!valid_handoff_authorization_uri(DeviceCode, Some(query)));
}
