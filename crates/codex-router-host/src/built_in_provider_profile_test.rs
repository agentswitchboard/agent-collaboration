use super::*;
use std::collections::BTreeSet;

#[test]
fn every_built_in_agent_has_a_distinct_endpoint_ordinal_and_flag_pair() {
    let profiles = ProviderKind::ALL.map(built_in_provider_profile);

    let endpoints = ProviderKind::ALL
        .map(ProviderKind::canonical_endpoint_id)
        .into_iter()
        .collect::<BTreeSet<_>>();
    let ordinals = profiles
        .iter()
        .map(|profile| profile.generation_ordinal)
        .collect::<BTreeSet<_>>();
    let flags = profiles
        .iter()
        .flat_map(|profile| [profile.command_flags.0, profile.command_flags.1])
        .collect::<BTreeSet<_>>();

    assert_eq!(endpoints.len(), profiles.len());
    assert_eq!(ordinals.len(), profiles.len());
    assert_eq!(flags.len(), profiles.len() * 2);
}

#[test]
fn each_endpoint_resolves_back_to_its_own_agent() {
    for provider in ProviderKind::ALL {
        let endpoint = provider.canonical_endpoint_id();

        assert_eq!(
            ProviderKind::from_canonical_endpoint_id(endpoint),
            Some(provider)
        );
    }
    assert_eq!(
        ProviderKind::from_canonical_endpoint_id("codex-local"),
        None
    );
}

#[test]
fn antigravity_starts_agy_under_its_own_endpoint_with_the_standard_picker() {
    let profile = built_in_provider_profile(ProviderKind::Antigravity);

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
