use super::*;

/// Wrong behavior rejected: a peer is told the endpoints in another order or spelling, or a
/// harness the Router serves is left out.
#[test]
fn a_peer_is_told_every_harness_endpoint_in_the_agreed_order() {
    assert_eq!(
        canonical_endpoint_ids(["acp-z-local".to_owned(), "acp-a-local".to_owned()]),
        [
            "claude-local",
            "codex-local",
            "antigravity-local",
            "cursor-local",
            "acp-a-local",
            "acp-z-local"
        ]
    );
    assert!(
        InteractiveHarness::ALL
            .iter()
            .all(|harness| PUBLISHED_HARNESSES.contains(harness))
    );
}
