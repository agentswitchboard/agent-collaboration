use super::{
    AccountAccessState, AccountCredentialState, AccountOwnershipKind, AttachmentBindingKind,
    ConnectorScopeKind, GrantCeilingMode, McpCallerKind, McpOperationStateKind, ToolRuleMode,
};

/// One closed code: its documented stored spellings and whether a text decodes.
type StoredSpellings = (&'static [&'static str], fn(&str) -> bool);

/// The stored spellings migration 0033 documents, and nothing else.
#[test]
fn closed_codes_store_their_documented_spellings_and_refuse_others() {
    let cases: &[StoredSpellings] = &[
        (&["org", "personal", "workspace_private"], |text| {
            ConnectorScopeKind::from_stored(text).is_ok()
        }),
        (&["org_shared", "personal_owner_only"], |text| {
            AccountOwnershipKind::from_stored(text).is_ok()
        }),
        (
            &["replacing", "connected", "disconnecting", "disconnected"],
            |text| AccountAccessState::from_stored(text).is_ok(),
        ),
        (&["active", "degraded", "reauth_required"], |text| {
            AccountCredentialState::from_stored(text).is_ok()
        }),
        (&["no_auth", "org_shared", "personal_owner_only"], |text| {
            AttachmentBindingKind::from_stored(text).is_ok()
        }),
        (&["allow", "ask", "deny", "auto_decide"], |text| {
            ToolRuleMode::from_stored(text).is_ok()
        }),
        (
            &["machine_session", "person_oauth", "workspace_bot"],
            |text| McpCallerKind::from_stored(text).is_ok(),
        ),
        (
            &[
                "ready",
                "pending",
                "armed",
                "completed",
                "ambiguous",
                "not_dispatched",
                "result_expired",
            ],
            |text| McpOperationStateKind::from_stored(text).is_ok(),
        ),
    ];
    for (spellings, decodes) in cases {
        for spelling in *spellings {
            assert!(decodes(spelling), "{spelling}");
            assert!(!decodes(&spelling.to_uppercase()), "{spelling}");
        }
        assert!(!decodes(""));
        assert!(!decodes("healthy"));
        assert!(!decodes("pending_connect"));
    }
}

/// Precedence is purely monotonic, `deny > ask > allow`, and the reserved
/// `auto_decide` never counts as looser than a human ask.
#[test]
fn strictest_is_monotonic_and_auto_decide_is_never_v1() {
    use ToolRuleMode::{Allow, Ask, AutoDecide, Deny};
    for (left, right, expected) in [
        (Allow, Allow, Allow),
        (Allow, Ask, Ask),
        (Ask, Allow, Ask),
        (Ask, Deny, Deny),
        (Deny, Allow, Deny),
        (Allow, AutoDecide, AutoDecide),
    ] {
        assert_eq!(
            left.strictest(right).strictness(),
            expected.strictness(),
            "{left:?} {right:?}"
        );
    }
    assert!(!AutoDecide.is_v1());
    assert!([Allow, Ask, Deny].iter().all(|mode| mode.is_v1()));
    assert_eq!(GrantCeilingMode::Inherit.cap(), None);
    assert_eq!(GrantCeilingMode::Deny.cap(), Some(Deny));
}

/// For any two modes, the strictest never loosens either side.
#[hegel::test(test_cases = 200)]
fn strictest_never_loosens(case: hegel::TestCase) {
    use hegel::generators as gs;
    let modes = ToolRuleMode::ALL.to_vec();
    let left = case.draw(gs::sampled_from(modes.clone()));
    let right = case.draw(gs::sampled_from(modes));
    let chosen = left.strictest(right);
    assert!(chosen.strictness() >= left.strictness());
    assert!(chosen.strictness() >= right.strictness());
    assert!(chosen == left || chosen == right);
}
