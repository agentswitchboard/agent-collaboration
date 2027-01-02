use super::*;
use std::collections::BTreeSet;

#[test]
fn every_built_in_agent_has_a_distinct_endpoint_ordinal_and_launch_flags() {
    let profiles = ProviderKind::EXTERNAL_LAUNCHES
        .map(|provider| built_in_provider_profile(provider).unwrap());

    let endpoints = ProviderKind::EXTERNAL_LAUNCHES
        .map(ProviderKind::canonical_endpoint_id)
        .into_iter()
        .collect::<BTreeSet<_>>();
    let ordinals = profiles
        .iter()
        .map(|profile| profile.generation_ordinal)
        .collect::<BTreeSet<_>>();
    let flags = profiles
        .iter()
        .flat_map(|profile| std::iter::once(profile.command_flags.0).chain(profile.command_flags.1))
        .collect::<BTreeSet<_>>();

    assert_eq!(endpoints.len(), profiles.len());
    assert_eq!(ordinals.len(), profiles.len());
    assert_eq!(flags.len(), 5);
    assert_eq!(
        built_in_provider_profile(ProviderKind::ClaudeCode)
            .unwrap()
            .command_flags,
        ("--claude-sdk-path", None)
    );
}

#[test]
fn each_endpoint_resolves_back_to_its_own_agent() {
    assert!(built_in_provider_profile(ProviderKind::Codex).is_err());
    assert_eq!(
        serde_json::to_string(&ProviderKind::Codex).unwrap(),
        r#""codex""#
    );
    for provider in ProviderKind::ALL {
        let endpoint = provider.canonical_endpoint_id();

        assert_eq!(
            ProviderKind::from_canonical_endpoint_id(endpoint),
            Some(provider)
        );
    }
    assert_eq!(
        ProviderKind::from_canonical_endpoint_id("codex-local"),
        Some(ProviderKind::Codex)
    );
}

#[test]
fn antigravity_starts_agy_under_its_own_endpoint_with_the_standard_picker() {
    let profile = built_in_provider_profile(ProviderKind::Antigravity).unwrap();

    assert_eq!(
        ProviderKind::Antigravity.canonical_endpoint_id(),
        "antigravity-local"
    );
    assert_eq!(profile.label, "Antigravity");
    assert_eq!(profile.default_executable, "agy");
    assert_eq!(
        profile.model_picker,
        acp_client_runtime::ProviderModelPicker::Standard
    );
}
