use fleet_identity_protocol::HarnessKind;
use switchboard_credentials_store::StoredCredentialHarness;

use super::{InteractiveHarness, UnknownInteractiveHarness};

#[test]
fn each_admissible_harness_names_its_endpoint_central_program_and_stored_tag() {
    let expected = [
        (
            "antigravity",
            "antigravity-local",
            HarnessKind::Antigravity,
            StoredCredentialHarness::Antigravity,
        ),
        (
            "claude",
            "claude-local",
            HarnessKind::Claude,
            StoredCredentialHarness::Claude,
        ),
        (
            "codex",
            "codex-local",
            HarnessKind::Codex,
            StoredCredentialHarness::Codex,
        ),
        (
            "cursor",
            "cursor-local",
            HarnessKind::Cursor,
            StoredCredentialHarness::Cursor,
        ),
    ];
    for (spelling, endpoint_id, program, stored) in expected {
        let harness = InteractiveHarness::parse(spelling).unwrap();

        assert_eq!(harness.as_str(), spelling);
        assert_eq!(harness.endpoint_id(), endpoint_id);
        assert_eq!(harness.harness_kind(), program);
        assert_eq!(harness.stored(), stored);
        assert_eq!(InteractiveHarness::from_stored(stored), harness);
    }
}

#[test]
fn other_harness_names_are_refused() {
    for unknown in ["", "Claude", "claude-local", "gemini", "codex "] {
        assert_eq!(
            InteractiveHarness::parse(unknown),
            Err(UnknownInteractiveHarness(unknown.to_owned()))
        );
    }
}
