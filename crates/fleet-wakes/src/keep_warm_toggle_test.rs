//! The session's own toggle: on by default, off pauses an enabled inherited
//! policy, on restores exactly what it inherits, and it never enables a
//! policy the owner or the compiled default disabled.
use super::*;

/// Any mix of the subject's own overrides at org, workspace and machine,
/// harness-wide or for its model.
fn draw_owner_overrides(case: &hegel::TestCase, asking: &KeepWarmSubject) -> Vec<KeepWarmOverride> {
    let mut candidates = Vec::new();
    for (n, (kind, model_specific)) in (0_u64..).zip(PRECEDENCE) {
        let slot_model = match (model_specific, &asking.model) {
            (false, _) => None,
            (true, Some(running)) => Some(running.clone()),
            // A subject that reports no model has no model-specific slot.
            (true, None) => continue,
        };
        if kind != KeepWarmScopeKind::Session && case.draw(gs::booleans()) {
            candidates.push(override_for(
                asking.scope(kind),
                asking.harness.clone(),
                slot_model,
                draw_policy(case),
                n,
            ));
        }
    }
    candidates
}

#[test]
fn turning_off_pauses_and_turning_on_restores_exactly_what_the_session_inherits() {
    let mut reach = ReachTracker::new(&[
        "off pauses an enabled policy keeping its cadence",
        "on restores an enabled policy",
        "on stays disabled under a disabled policy",
    ]);
    hegel::Hegel::new(|case| toggle_pauses_and_restores(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(400))
        .run();
    eprintln!("keep-warm toggle reach: {reach:?}");
    reach.assert_all_reached();
}

fn toggle_pauses_and_restores(case: &hegel::TestCase, reach: &mut ReachTracker) {
    // Arrange
    let running = case.draw(gs::booleans()).then(|| model("gpt-5"));
    let asking = subject_running(harness(case.draw(gs::integers::<u8>())), running);
    let candidates = draw_owner_overrides(case, &asking);

    // Act
    let on = resolve_keep_warm(&asking, &candidates, true).unwrap();
    let off = resolve_keep_warm(&asking, &candidates, false).unwrap();
    let on_again = resolve_keep_warm(&asking, &candidates, true).unwrap();

    // Assert
    assert!(on.session_toggle_enabled);
    assert!(!off.session_toggle_enabled);
    assert_eq!(
        on_again, on,
        "turning back on restores the inherited policy"
    );
    assert!(
        !matches!(on.source, KeepWarmSource::SessionToggleOff { .. }),
        "an on toggle never reports itself as the source"
    );
    match on.policy {
        KeepWarmPolicy::Enabled(cadence) => {
            assert_eq!(
                (off.policy, off.source),
                (
                    KeepWarmPolicy::Disabled,
                    KeepWarmSource::SessionToggleOff { inherited: cadence }
                ),
                "off pauses an enabled policy and keeps its cadence"
            );
            reach.mark("off pauses an enabled policy keeping its cadence");
            reach.mark("on restores an enabled policy");
        }
        KeepWarmPolicy::Disabled => {
            assert_eq!(
                (off.policy, off.source),
                (KeepWarmPolicy::Disabled, on.source),
                "off leaves a disabled policy and its owner source alone"
            );
            reach.mark("on stays disabled under a disabled policy");
        }
    }
}

/// The receipt label for an owner disable at `PRECEDENCE[1..]`'s slot.
const OWNER_DISABLE_REACH: [&str; 6] = [
    "on capped by machine(model) disable",
    "on capped by machine disable",
    "on capped by workspace(model) disable",
    "on capped by workspace disable",
    "on capped by org(model) disable",
    "on capped by org disable",
];

#[test]
fn a_session_turned_on_never_bypasses_an_owner_disable() {
    let mut reach = ReachTracker::new(&OWNER_DISABLE_REACH);
    hegel::Hegel::new(|case| owner_disable_caps_the_toggle(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    eprintln!("keep-warm owner-disable cap reach: {reach:?}");
    reach.assert_all_reached();
}

fn owner_disable_caps_the_toggle(case: &hegel::TestCase, reach: &mut ReachTracker) {
    // Arrange: an owner disable at one of the subject's broader scopes, with
    // only broader overrides beyond it (which it outranks).
    let asking = subject_running(
        harness(case.draw(gs::integers::<u8>())),
        Some(model("gpt-5")),
    );
    let owner_slots = &PRECEDENCE[1..];
    let at = case.draw(gs::integers::<usize>().max_value(owner_slots.len() - 1));
    let (kind, model_specific) = owner_slots[at];
    let disable = override_for(
        asking.scope(kind),
        asking.harness.clone(),
        model_specific.then(|| model("gpt-5")),
        KeepWarmPolicy::Disabled,
        1,
    );
    let mut candidates = vec![disable.clone()];
    for (n, (broader_kind, broader_model)) in (2_u64..).zip(&owner_slots[at + 1..]) {
        if case.draw(gs::booleans()) {
            candidates.push(override_for(
                asking.scope(*broader_kind),
                asking.harness.clone(),
                broader_model.then(|| model("gpt-5")),
                KeepWarmPolicy::Enabled(KeepWarmCadence::new(10, 1).unwrap()),
                n,
            ));
        }
    }

    for toggle in [true, false] {
        // Act
        let resolved = resolve_keep_warm(&asking, &candidates, toggle).unwrap();

        // Assert: disabled with the owner's override as the source.
        assert_eq!(resolved.policy, KeepWarmPolicy::Disabled);
        assert_eq!(
            resolved.source,
            KeepWarmSource::Override {
                scope: disable.scope.clone(),
                override_id: disable.override_id.clone(),
                model: disable.model.clone(),
            }
        );
        assert_eq!(resolved.session_toggle_enabled, toggle);
    }
    reach.mark(OWNER_DISABLE_REACH[at]);
}

#[test]
fn a_disabled_compiled_default_stays_off_whatever_the_toggle() {
    for harness in [HarnessKind::Cursor, HarnessKind::Codex] {
        for toggle in [true, false] {
            let resolved = resolve_keep_warm(&subject(harness.clone()), &[], toggle).unwrap();
            assert_eq!(resolved.policy, KeepWarmPolicy::Disabled);
            assert_eq!(resolved.source, KeepWarmSource::CompiledDefault);
        }
    }
    for (harness, minutes, pings) in [
        (HarnessKind::Claude, 55, 3),
        (HarnessKind::Antigravity, 23, 2),
    ] {
        let paused = resolve_keep_warm(&subject(harness), &[], false).unwrap();
        assert_eq!(paused.policy, KeepWarmPolicy::Disabled);
        assert_eq!(
            paused.source,
            KeepWarmSource::SessionToggleOff {
                inherited: KeepWarmCadence::new(minutes, pings).unwrap()
            }
        );
    }
}
