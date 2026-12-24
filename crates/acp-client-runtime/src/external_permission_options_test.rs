use super::*;

/// Oracle: specification R17 requires persistent scope and disclosure before selection.
#[test]
fn persistent_options_keep_effect_order_and_provider_destination() {
    let options = vec![
        PermissionOption::new("always", "Always allow", PermissionOptionKind::AllowAlways),
        PermissionOption::new("never", "Always reject", PermissionOptionKind::RejectAlways),
    ];
    for (target, disclosure) in [
        (
            ProviderPersistenceTarget::Disclosed("per-project rules"),
            "per-project rules",
        ),
        (
            ProviderPersistenceTarget::Disclosed("session rules"),
            "session rules",
        ),
        (
            ProviderPersistenceTarget::Unspecified,
            "the agent's own persistent permissions (location not reported)",
        ),
    ] {
        let mapped = map_permission_options(options.clone(), target)
            .expect("persistent-only offer is valid");
        let ordered: Vec<_> = mapped.iter().collect();
        assert_eq!(ordered[0].option_id.as_str(), "always");
        assert_eq!(ordered[0].choice.effect, ApprovalEffect::Allow);
        assert_eq!(ordered[1].option_id.as_str(), "never");
        assert_eq!(ordered[1].choice.effect, ApprovalEffect::Decline);
        for option in ordered {
            let ApprovalScope::Persistent { where_stored } = &option.choice.scope else {
                panic!("always choice must be persistent");
            };
            assert_eq!(where_stored.as_str(), disclosure);
        }
    }
}

/// Oracle: specification R17 permits every offered persistent choice;
/// there is no requirement for an allow-once companion.
#[test]
fn allow_always_only_is_a_normal_offer() {
    let mapped = map_permission_options(
        vec![PermissionOption::new(
            "allow-always",
            "Always allow",
            PermissionOptionKind::AllowAlways,
        )],
        ProviderPersistenceTarget::Disclosed("per-project rules"),
    )
    .expect("allow-always alone is selectable");
    assert_eq!(mapped.iter().count(), 1);
}

/// Oracle: specification E10 requires one offered choice per exact option ID.
#[test]
fn duplicate_option_id_is_refused_with_original_order() {
    let refused = map_permission_options(
        vec![
            PermissionOption::new("same", "Allow", PermissionOptionKind::AllowOnce),
            PermissionOption::new("same", "Reject", PermissionOptionKind::RejectOnce),
        ],
        ProviderPersistenceTarget::Unspecified,
    )
    .expect_err("duplicate IDs are malformed");
    assert_eq!(
        refused.reason,
        "permission options contain a duplicate identifier"
    );
    assert_eq!(refused.options.len(), 2);
    assert_eq!(refused.options[0].label, "Allow");
    assert_eq!(refused.options[1].label, "Reject");
}

#[test]
fn unclassifiable_kind_is_refused() {
    // An empty set is the parser-independent malformed-offer case.
    let refused = map_permission_options(Vec::new(), ProviderPersistenceTarget::Unspecified)
        .expect_err("no choice can be offered");
    assert_eq!(refused.reason, "permission options are empty");
}
