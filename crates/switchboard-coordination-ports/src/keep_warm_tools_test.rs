#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;

#[test]
fn set_arguments_enforce_cadence_and_scope_rules() {
    let valid_org_default = KeepWarmSetArguments {
        scope: KeepWarmScopeKindArg::Org,
        scope_id: None,
        harness: HarnessKind::Claude,
        enabled: true,
        every_minutes: Some(30),
        for_hours: Some(6),
    };
    assert!(valid_org_default.into_request().is_ok());

    let missing_workspace_id = KeepWarmSetArguments {
        scope: KeepWarmScopeKindArg::Workspace,
        scope_id: None,
        harness: HarnessKind::Claude,
        enabled: false,
        every_minutes: None,
        for_hours: None,
    };
    assert!(matches!(
        missing_workspace_id.into_request(),
        Err(KeepWarmToolRefusal::InvalidArguments { .. })
    ));

    let disabled_with_cadence = KeepWarmSetArguments {
        scope: KeepWarmScopeKindArg::Machine,
        scope_id: None,
        harness: HarnessKind::Cursor,
        enabled: false,
        every_minutes: Some(25),
        for_hours: None,
    };
    assert!(matches!(
        disabled_with_cadence.into_request(),
        Err(KeepWarmToolRefusal::InvalidArguments { .. })
    ));

    let out_of_range = KeepWarmSetArguments {
        scope: KeepWarmScopeKindArg::Machine,
        scope_id: None,
        harness: HarnessKind::Claude,
        enabled: true,
        every_minutes: Some(1_441),
        for_hours: Some(8),
    };
    assert!(matches!(
        out_of_range.into_request(),
        Err(KeepWarmToolRefusal::InvalidArguments { .. })
    ));
}

#[test]
fn list_arguments_require_complete_cursor_and_bounded_limit() {
    let partial = KeepWarmListArguments {
        after_scope: Some(KeepWarmScopeKindArg::Org),
        after_scope_id: None,
        after_harness: Some(HarnessKind::Claude),
        limit: Some(10),
    };
    assert!(matches!(
        partial.into_request(),
        Err(KeepWarmToolRefusal::InvalidArguments { .. })
    ));

    let too_large = KeepWarmListArguments {
        limit: Some(KEEP_WARM_PAGE_MAX + 1),
        ..Default::default()
    };
    assert!(matches!(
        too_large.into_request(),
        Err(KeepWarmToolRefusal::InvalidArguments { .. })
    ));
}
