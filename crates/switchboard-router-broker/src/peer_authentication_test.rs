use super::*;

#[test]
fn release_policies_pin_team_identity_and_each_peers_own_floor_without_cdhashes() {
    let expected = [
        (
            PeerBinary::Gateway,
            "dev.shravansunder.agentstudio-gateway",
            MIN_GATEWAY_VERSION,
        ),
        (
            PeerBinary::Daemon,
            "dev.shravansunder.agentstudio-daemon",
            MIN_DAEMON_VERSION,
        ),
    ];
    for (peer, identifier, floor) in expected {
        let policy = release_policy_for(peer);
        assert_eq!(policy.identifier, identifier);
        assert_eq!(policy.team_id, "974QD84WVC");
        assert!(policy.allowed_cdhashes.is_none());
        assert_eq!(policy.min_version, Some(floor));
        assert!(policy.require_hardened_runtime);
        assert!(policy.require_empty_entitlements);
        assert!(policy.allowed_entitlements.is_empty());

        let release = MacOsPeerAuthenticator::for_release();
        let built = release.policy_for(peer);
        assert_eq!(built.identifier, identifier);
        assert_eq!(built.min_version, Some(floor));
        assert!(built.allowed_cdhashes.is_none());
    }
    assert_eq!(MIN_GATEWAY_VERSION, ReleaseVersion::new(0, 1, 0));
    assert_eq!(MIN_DAEMON_VERSION, ReleaseVersion::new(0, 1, 0));
    assert_eq!(
        PeerBinary::ALL.map(PeerBinary::role),
        [BrokerRole::Gateway, BrokerRole::Daemon]
    );
}

#[cfg(debug_assertions)]
#[test]
fn debug_policies_use_debug_identifiers_without_a_version_floor() {
    let debug = MacOsPeerAuthenticator::for_debug();
    for (peer, identifier) in [
        (
            PeerBinary::Gateway,
            "dev.shravansunder.agentstudio-gateway.debug",
        ),
        (
            PeerBinary::Daemon,
            "dev.shravansunder.agentstudio-daemon.debug",
        ),
    ] {
        let policy = debug.policy_for(peer);
        assert_eq!(policy.identifier, identifier);
        assert_eq!(policy.team_id, TEAM);
        assert!(policy.allowed_cdhashes.is_none());
        assert!(policy.min_version.is_none());
        assert!(policy.require_hardened_runtime);
        assert!(policy.require_empty_entitlements);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn signed_test_profile_pins_the_cdhash_without_a_version_floor() {
    let pin = [7; 20];
    let signed = MacOsPeerAuthenticator::signed_test_peer(pin);
    let policy = signed.policy_for(PeerBinary::Daemon);
    assert_eq!(policy.identifier, "dev.shravansunder.test.integration");
    assert_eq!(policy.allowed_cdhashes, Some([pin].as_slice()));
    assert!(policy.min_version.is_none());
}
