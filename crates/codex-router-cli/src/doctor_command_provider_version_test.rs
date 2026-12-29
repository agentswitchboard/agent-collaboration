use super::{ProviderVersionStatus, classify_claude_acp_version, release_numbers};

fn status_of(version: &str) -> ProviderVersionStatus {
    classify_claude_acp_version(Some(version.to_owned())).status
}

#[test]
fn versions_compare_by_number_not_by_text() {
    // As text "0.9.0" sorts after "0.117.0"; as a release it is older.
    assert_eq!(status_of("0.9.0"), ProviderVersionStatus::Outdated);
    assert_eq!(
        status_of("0.1000.0"),
        ProviderVersionStatus::UnqualifiedNewer
    );
    assert_eq!(
        status_of("0.117.1"),
        ProviderVersionStatus::UnqualifiedNewer
    );
    assert_eq!(status_of("0.116.99"), ProviderVersionStatus::Outdated);
    assert_eq!(status_of("1.0.0"), ProviderVersionStatus::UnqualifiedNewer);
    assert_eq!(status_of("0.117.0"), ProviderVersionStatus::Qualified);
}

#[test]
fn pre_releases_and_malformed_versions_are_unknown_with_a_pin_command() {
    for version in [
        "0.117.0-beta.1",
        "0.117",
        "0.117.0.1",
        "v0.117.0",
        "",
        "0.+1.0",
    ] {
        let report = classify_claude_acp_version(Some(version.to_owned()));
        assert_eq!(report.status, ProviderVersionStatus::Unknown, "{version:?}");
        assert!(
            report.warning.as_deref().is_some_and(|warning| warning
                .contains("pnpm add -g @agentclientprotocol/claude-agent-acp@0.117.0")),
            "{version:?}: {:?}",
            report.warning
        );
    }
    assert_eq!(release_numbers("0.117.0"), Some((0, 117, 0)));
    assert_eq!(release_numbers("0.117"), None);
}

#[test]
fn only_the_qualified_release_has_no_warning() {
    let qualified = classify_claude_acp_version(Some("0.117.0".to_owned()));
    assert_eq!(qualified.warning, None);
    assert_eq!(qualified.qualified_version, "0.117.0");
    let missing = classify_claude_acp_version(None);
    assert_eq!(missing.status, ProviderVersionStatus::Unknown);
    assert_eq!(missing.installed_version, None);
    assert!(missing.warning.is_some());
}
