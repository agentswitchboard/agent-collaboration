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

#[test]
fn strictest_is_monotonic_and_auto_decide_is_never_v1() {
    use ToolRuleMode::{Allow, Ask, AutoDecide, Deny};
    assert_eq!(AutoDecide.strictest(Ask), Ask);
    assert_eq!(Ask.strictest(AutoDecide), Ask);
    let ordered = [Allow, AutoDecide, Ask, Deny];
    assert_eq!(ordered.map(ToolRuleMode::strictness), [0, 1, 2, 3]);
    assert_eq!(ordered.len(), ToolRuleMode::ALL.len());
    for (i, left) in ordered.into_iter().enumerate() {
        assert_eq!(left.strictest(left), left);
        for (j, right) in ordered.into_iter().enumerate() {
            assert_eq!(left.strictest(right), ordered[i.max(j)]);
            assert_eq!(left.strictest(right), right.strictest(left));
            for third in ordered {
                assert_eq!(
                    left.strictest(right).strictest(third),
                    left.strictest(right.strictest(third))
                );
            }
        }
    }
    assert!(!AutoDecide.is_v1());
    assert!([Allow, Ask, Deny].iter().all(|mode| mode.is_v1()));
    assert_eq!(GrantCeilingMode::Inherit.cap(), None);
    assert_eq!(GrantCeilingMode::Deny.cap(), Some(Deny));
}

#[test]
fn strictest_never_loosens() {
    use ToolRuleMode::{Ask, AutoDecide};
    use hegel::generators as gs;
    let mut hits = [0_usize; 2];
    hegel::Hegel::new(|case: hegel::TestCase| {
        let left = case.draw(gs::sampled_from(ToolRuleMode::ALL.to_vec()));
        let right = case.draw(gs::sampled_from(ToolRuleMode::ALL.to_vec()));
        let chosen = left.strictest(right);
        assert!(chosen.strictness() >= left.strictness());
        assert!(chosen.strictness() >= right.strictness());
        assert!(chosen == left || chosen == right);
        if matches!((left, right), (AutoDecide, Ask) | (Ask, AutoDecide)) {
            assert_eq!(chosen, Ask);
            hits[usize::from(left == Ask)] += 1;
        }
    })
    .settings(hegel::Settings::new().test_cases(2000))
    .run();
    eprintln!("(auto,ask) and (ask,auto) reach {hits:?}");
    assert!(hits.into_iter().all(|count| count > 0));
}
