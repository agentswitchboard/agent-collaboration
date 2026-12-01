use super::*;
use hegel::generators as gs;

fn id(number: u64) -> String {
    format!("019f0000-0000-7000-8000-{number:012x}")
}

fn subject(harness: HarnessKind) -> KeepWarmSubject {
    KeepWarmSubject {
        organization: id(1).try_into().unwrap(),
        workspace: id(2).parse().unwrap(),
        machine: id(3).parse().unwrap(),
        session: id(4).try_into().unwrap(),
        harness,
    }
}

fn harness(choice: u8) -> HarnessKind {
    match choice % 3 {
        0 => HarnessKind::Codex,
        1 => HarnessKind::Claude,
        _ => HarnessKind::Cursor,
    }
}

fn time() -> EngineTime {
    EngineTime::from_timestamp_millis(1_900_000_000_000).unwrap()
}

fn override_at(
    scope: KeepWarmScope,
    harness: HarnessKind,
    policy: KeepWarmPolicy,
    n: u64,
) -> KeepWarmOverride {
    KeepWarmOverride {
        override_id: id(0x100 + n).parse().unwrap(),
        scope,
        harness,
        policy,
        created_at: time(),
        updated_at: time(),
    }
}

fn draw_policy(case: &hegel::TestCase) -> KeepWarmPolicy {
    if case.draw(gs::integers::<u8>().max_value(1)) == 0 {
        KeepWarmPolicy::Disabled
    } else {
        KeepWarmPolicy::Enabled(
            KeepWarmCadence::new(
                case.draw(gs::integers::<u16>().min_value(1).max_value(1_440)),
                case.draw(gs::integers::<u16>().min_value(1).max_value(168)),
            )
            .unwrap(),
        )
    }
}

/// A scope of the given width for an entity that is not the subject's.
fn foreign_scope(kind: KeepWarmScopeKind, n: u64) -> KeepWarmScope {
    let other = id(0x900 + n);
    match kind {
        KeepWarmScopeKind::Organization => KeepWarmScope::Organization(other.try_into().unwrap()),
        KeepWarmScopeKind::Workspace => KeepWarmScope::Workspace(other.parse().unwrap()),
        KeepWarmScopeKind::Machine => KeepWarmScope::Machine(other.parse().unwrap()),
        KeepWarmScopeKind::Session => KeepWarmScope::Session(other.try_into().unwrap()),
    }
}

#[hegel::test(test_cases = 400)]
fn the_narrowest_covering_override_wins_and_nothing_else_matters(case: hegel::TestCase) {
    // Arrange: some of the subject's own scopes carry an override, mixed with
    // overrides for other entities and other harnesses, in any order.
    let asking = subject(harness(case.draw(gs::integers::<u8>())));
    let mut candidates = Vec::new();
    let mut expected = None;
    for (n, kind) in (0_u64..).zip(KeepWarmScopeKind::ALL) {
        if case.draw(gs::integers::<u8>().max_value(1)) == 1 {
            let covering = override_at(
                asking.scope(kind),
                asking.harness.clone(),
                draw_policy(&case),
                n,
            );
            expected = Some(covering.clone());
            candidates.push(covering);
        }
        if case.draw(gs::integers::<u8>().max_value(1)) == 1 {
            candidates.push(override_at(
                foreign_scope(kind, n),
                asking.harness.clone(),
                draw_policy(&case),
                10 + n,
            ));
        }
        let other_harness = harness(case.draw(gs::integers::<u8>()));
        if other_harness != asking.harness && case.draw(gs::integers::<u8>().max_value(1)) == 1 {
            candidates.push(override_at(
                asking.scope(kind),
                other_harness,
                draw_policy(&case),
                20 + n,
            ));
        }
    }
    let count = candidates.len();
    let rotation = case.draw(gs::integers::<usize>().max_value(count));
    candidates.rotate_left(rotation.min(count));
    if case.draw(gs::integers::<u8>().max_value(1)) == 1 {
        candidates.reverse();
    }

    // Act
    let resolved = resolve_keep_warm(&asking, &candidates).unwrap();

    // Assert: the oracle walks the subject's scopes narrowest first.
    let oracle = match expected {
        Some(chosen) => EffectiveKeepWarm {
            policy: chosen.policy,
            source: KeepWarmSource::Override {
                scope: chosen.scope,
                override_id: chosen.override_id,
            },
        },
        None => EffectiveKeepWarm {
            policy: compiled_keep_warm_default(&asking.harness),
            source: KeepWarmSource::CompiledDefault,
        },
    };
    assert_eq!(resolved, oracle);
    assert_eq!(
        resolve_keep_warm(&asking, &candidates).unwrap(),
        resolved,
        "resolution is repeatable"
    );
}

#[hegel::test(test_cases = 200)]
fn two_overrides_for_one_scope_and_harness_are_refused_wherever_they_sit(case: hegel::TestCase) {
    let asking = subject(harness(case.draw(gs::integers::<u8>())));
    let duplicated = KeepWarmScopeKind::ALL[case.draw(gs::integers::<usize>().max_value(3))];
    let mut candidates = vec![
        override_at(
            asking.scope(duplicated),
            asking.harness.clone(),
            draw_policy(&case),
            1,
        ),
        override_at(
            asking.scope(duplicated),
            asking.harness.clone(),
            draw_policy(&case),
            2,
        ),
    ];
    // A narrower override does not hide the corrupt pair.
    for (n, kind) in (3_u64..).zip(KeepWarmScopeKind::ALL) {
        if kind != duplicated && case.draw(gs::integers::<u8>().max_value(1)) == 1 {
            candidates.push(override_at(
                asking.scope(kind),
                asking.harness.clone(),
                draw_policy(&case),
                n,
            ));
        }
    }
    let count = candidates.len();
    let rotation = case.draw(gs::integers::<usize>().max_value(count));
    candidates.rotate_left(rotation.min(count));

    assert_eq!(
        resolve_keep_warm(&asking, &candidates),
        Err(KeepWarmConflict(duplicated))
    );
}

#[hegel::test(test_cases = 300)]
fn a_cadence_exists_exactly_inside_its_bounds(case: hegel::TestCase) {
    let minutes = case.draw(gs::integers::<u16>());
    let hours = case.draw(gs::integers::<u16>());
    let built = KeepWarmCadence::new(minutes, hours);
    match (
        KEEP_WARM_EVERY_MINUTES.contains(&minutes),
        KEEP_WARM_FOR_HOURS.contains(&hours),
    ) {
        (true, true) => {
            let cadence = built.unwrap();
            assert_eq!(
                (cadence.every_minutes(), cadence.for_hours()),
                (minutes, hours)
            );
        }
        (false, _) => assert_eq!(built, Err(KeepWarmCadenceRefusal::EveryMinutesOutOfRange)),
        (true, false) => assert_eq!(built, Err(KeepWarmCadenceRefusal::ForHoursOutOfRange)),
    }
}

#[test]
fn compiled_defaults_keep_only_claude_warm_at_fifty_five_minutes_for_eight_hours() {
    assert_eq!(
        compiled_keep_warm_default(&HarnessKind::Claude),
        KeepWarmPolicy::Enabled(KeepWarmCadence::new(55, 8).unwrap())
    );
    assert_eq!(
        compiled_keep_warm_default(&HarnessKind::Codex),
        KeepWarmPolicy::Disabled
    );
    assert_eq!(
        compiled_keep_warm_default(&HarnessKind::Cursor),
        KeepWarmPolicy::Disabled
    );
}

#[test]
fn a_narrower_disable_turns_off_a_broader_enable_and_the_reverse() {
    let warm = KeepWarmPolicy::Enabled(KeepWarmCadence::new(30, 2).unwrap());
    let claude = subject(HarnessKind::Claude);
    let session_off = override_at(
        claude.scope(KeepWarmScopeKind::Session),
        HarnessKind::Claude,
        KeepWarmPolicy::Disabled,
        1,
    );
    let org_on = override_at(
        claude.scope(KeepWarmScopeKind::Organization),
        HarnessKind::Claude,
        warm,
        2,
    );
    assert_eq!(
        resolve_keep_warm(&claude, &[org_on, session_off])
            .unwrap()
            .policy,
        KeepWarmPolicy::Disabled
    );

    let codex = subject(HarnessKind::Codex);
    let machine_on = override_at(
        codex.scope(KeepWarmScopeKind::Machine),
        HarnessKind::Codex,
        warm,
        3,
    );
    let resolved = resolve_keep_warm(&codex, std::slice::from_ref(&machine_on)).unwrap();
    assert_eq!(resolved.policy, warm);
    assert_eq!(
        resolved.source,
        KeepWarmSource::Override {
            scope: machine_on.scope,
            override_id: machine_on.override_id
        }
    );
}

#[test]
fn an_override_id_is_a_canonical_uuid_v7() {
    assert!(id(7).parse::<KeepWarmOverrideId>().is_ok());
    assert!(
        "019F0000-0000-7000-8000-000000000007"
            .parse::<KeepWarmOverrideId>()
            .is_err()
    );
    assert!(
        "01890f2e-7b4c-4cc0-98c4-000000000001"
            .parse::<KeepWarmOverrideId>()
            .is_err()
    );
    assert!("not-an-id".parse::<KeepWarmOverrideId>().is_err());
}

#[test]
fn an_override_id_needs_the_rfc_4122_variant_from_text_and_from_a_minted_uuid() {
    for variant in ['8', '9', 'a', 'b'] {
        let text = format!("019f0000-0000-7000-{variant}000-000000000042");
        let minted = uuid::Uuid::parse_str(&text).unwrap();
        assert!(text.parse::<KeepWarmOverrideId>().is_ok(), "{text}");
        assert!(KeepWarmOverrideId::try_from(minted).is_ok(), "{text}");
    }
    // NCS (0-7), Microsoft (c-d) and future (e-f) variant nibbles.
    for variant in ['0', '7', 'c', 'e'] {
        let text = format!("019f0000-0000-7000-{variant}000-000000000042");
        let minted = uuid::Uuid::parse_str(&text).unwrap();
        assert_eq!(
            text.parse::<KeepWarmOverrideId>(),
            Err(KeepWarmIdRefusal),
            "{text}"
        );
        assert_eq!(
            KeepWarmOverrideId::try_from(minted),
            Err(KeepWarmIdRefusal),
            "{text}"
        );
    }
}
