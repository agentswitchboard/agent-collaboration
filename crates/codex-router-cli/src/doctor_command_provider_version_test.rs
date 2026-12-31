use super::{ProviderVersionStatus, classify_claude_sdk_version, release_numbers};

#[test]
fn versions_compare_by_number_not_by_text() {
    for (version, status) in [
        ("0.3.90", ProviderVersionStatus::Outdated),
        ("0.3.340", ProviderVersionStatus::Outdated),
        ("0.3.341", ProviderVersionStatus::Qualified),
        ("0.3.342", ProviderVersionStatus::UnqualifiedNewer),
        ("0.3.1000", ProviderVersionStatus::UnqualifiedNewer),
        ("1.0.0", ProviderVersionStatus::UnqualifiedNewer),
    ] {
        let report = classify_claude_sdk_version(Some(version.to_owned()));
        assert_eq!(report.status, status, "{version}");
        assert_eq!(report.qualified_version, "0.3.341");
        assert_eq!(report.installed_version.as_deref(), Some(version));
        assert_eq!(
            report.warning.is_none(),
            status == ProviderVersionStatus::Qualified
        );
    }
}

#[test]
fn missing_pre_release_and_malformed_versions_are_unknown_with_a_pin_command() {
    for version in [
        None,
        Some("0.3.341-beta.1"),
        Some("0.3"),
        Some("0.3.341.1"),
        Some("v0.3.341"),
        Some(""),
        Some("0.+1.0"),
    ] {
        let report = classify_claude_sdk_version(version.map(str::to_owned));
        assert_eq!(report.status, ProviderVersionStatus::Unknown, "{version:?}");
        assert_eq!(report.installed_version.as_deref(), version);
        assert!(
            report
                .warning
                .as_deref()
                .is_some_and(|warning| warning
                    .contains("pnpm add -g @anthropic-ai/claude-agent-sdk@0.3.341")),
            "{version:?}: {:?}",
            report.warning
        );
    }
    assert_eq!(release_numbers("0.3.341"), Some((0, 3, 341)));
    assert_eq!(release_numbers("0.3"), None);
}
