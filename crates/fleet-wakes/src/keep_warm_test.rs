use super::*;
use central_engine_test_support::reach::ReachTracker;
use hegel::generators as gs;

#[path = "keep_warm_toggle_test.rs"]
mod toggle;

fn id(number: u64) -> String {
    format!("019f0000-0000-7000-8000-{number:012x}")
}

fn model(name: &str) -> KeepWarmModelKey {
    KeepWarmModelKey::normalize(name).unwrap()
}

fn subject_running(harness: HarnessKind, running: Option<KeepWarmModelKey>) -> KeepWarmSubject {
    KeepWarmSubject {
        organization: id(1).try_into().unwrap(),
        workspace: id(2).parse().unwrap(),
        machine: id(3).parse().unwrap(),
        session: id(4).try_into().unwrap(),
        harness,
        model: running,
    }
}

fn subject(harness: HarnessKind) -> KeepWarmSubject {
    subject_running(harness, None)
}

fn harness(choice: u8) -> HarnessKind {
    match choice % 4 {
        0 => HarnessKind::Codex,
        1 => HarnessKind::Claude,
        2 => HarnessKind::Cursor,
        _ => HarnessKind::Antigravity,
    }
}

fn time() -> EngineTime {
    EngineTime::from_timestamp_millis(1_900_000_000_000).unwrap()
}

fn override_for(
    scope: KeepWarmScope,
    harness: HarnessKind,
    for_model: Option<KeepWarmModelKey>,
    policy: KeepWarmPolicy,
    n: u64,
) -> KeepWarmOverride {
    KeepWarmOverride {
        override_id: id(0x100 + n).parse().unwrap(),
        scope,
        harness,
        model: for_model,
        policy,
        created_at: time(),
        updated_at: time(),
    }
}

fn override_at(
    scope: KeepWarmScope,
    harness: HarnessKind,
    policy: KeepWarmPolicy,
    n: u64,
) -> KeepWarmOverride {
    override_for(scope, harness, None, policy, n)
}

fn draw_policy(case: &hegel::TestCase) -> KeepWarmPolicy {
    if case.draw(gs::integers::<u8>().max_value(1)) == 0 {
        KeepWarmPolicy::Disabled
    } else {
        KeepWarmPolicy::Enabled(
            KeepWarmCadence::new(
                case.draw(gs::integers::<u16>().min_value(1).max_value(1_440)),
                case.draw(gs::integers::<u16>().min_value(1).max_value(1000)),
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

/// The precedence the design names, narrowest first: session, then
/// machine(model) > machine > workspace(model) > workspace > org(model) > org.
const PRECEDENCE: [(KeepWarmScopeKind, bool); 7] = [
    (KeepWarmScopeKind::Session, false),
    (KeepWarmScopeKind::Machine, true),
    (KeepWarmScopeKind::Machine, false),
    (KeepWarmScopeKind::Workspace, true),
    (KeepWarmScopeKind::Workspace, false),
    (KeepWarmScopeKind::Organization, true),
    (KeepWarmScopeKind::Organization, false),
];

/// The receipt label for the precedence slot at the same index, then the
/// compiled default when no slot applies.
const PRECEDENCE_REACH: [&str; 8] = [
    "session wins",
    "machine(model) wins",
    "machine wins",
    "workspace(model) wins",
    "workspace wins",
    "org(model) wins",
    "org wins",
    "compiled default",
];

#[test]
fn the_narrowest_covering_override_wins_with_a_model_override_ahead_of_its_scope() {
    let mut reach = ReachTracker::new(&PRECEDENCE_REACH);
    hegel::Hegel::new(|case| narrowest_covering_override_wins(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(500))
        .run();
    eprintln!("keep-warm precedence reach: {reach:?}");
    reach.assert_all_reached();
}

fn narrowest_covering_override_wins(case: &hegel::TestCase, reach: &mut ReachTracker) {
    // Arrange: a subject that may or may not report its model. Its own
    // precedence slots from a drawn narrowest one outward may carry an
    // override (the narrowest always does; none when it is past the list),
    // mixed with overrides for other entities, other harnesses and other
    // models, in any order.
    let running = case
        .draw(gs::booleans())
        .then(|| model(case.draw(gs::sampled_from(vec!["gpt-5", "composer-1"]))));
    let asking = subject_running(harness(case.draw(gs::integers::<u8>())), running.clone());
    let other_model = model("claude-opus-4.5");
    let narrowest = case.draw(gs::integers::<usize>().max_value(PRECEDENCE.len()));
    let mut candidates = Vec::new();
    let mut present = Vec::new();
    for (n, (kind, model_specific)) in (0_u64..).zip(PRECEDENCE) {
        let slot_model = if model_specific {
            Some(running.clone().unwrap_or_else(|| model("gpt-5")))
        } else {
            None
        };
        let slot = usize::try_from(n).unwrap();
        let own = match slot.cmp(&narrowest) {
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Equal => true,
            std::cmp::Ordering::Greater => case.draw(gs::booleans()),
        };
        if own {
            let covering = override_for(
                asking.scope(kind),
                asking.harness.clone(),
                slot_model.clone(),
                draw_policy(case),
                n,
            );
            present.push(covering.clone());
            candidates.push(covering);
        }
        if case.draw(gs::booleans()) {
            candidates.push(override_for(
                foreign_scope(kind, n),
                asking.harness.clone(),
                slot_model.clone(),
                draw_policy(case),
                10 + n,
            ));
        }
        let other_harness = harness(case.draw(gs::integers::<u8>()));
        if other_harness != asking.harness && case.draw(gs::booleans()) {
            candidates.push(override_for(
                asking.scope(kind),
                other_harness,
                slot_model.clone(),
                draw_policy(case),
                20 + n,
            ));
        }
        if model_specific && case.draw(gs::booleans()) {
            candidates.push(override_for(
                asking.scope(kind),
                asking.harness.clone(),
                Some(other_model.clone()),
                draw_policy(case),
                30 + n,
            ));
        }
    }
    let count = candidates.len();
    let rotation = case.draw(gs::integers::<usize>().max_value(count));
    candidates.rotate_left(rotation.min(count));
    if case.draw(gs::booleans()) {
        candidates.reverse();
    }

    // Act: the session's toggle is on, so the inherited policy is effective.
    let resolved = resolve_keep_warm(&asking, &candidates, true).unwrap();

    // Assert: the oracle walks the precedence list; a model-specific slot
    // applies only when the subject reports that very model.
    let chosen = PRECEDENCE
        .iter()
        .enumerate()
        .find_map(|(slot, (kind, model_specific))| {
            present
                .iter()
                .find(|row| {
                    row.scope.kind() == *kind
                        && row.model.is_some() == *model_specific
                        && row
                            .model
                            .as_ref()
                            .is_none_or(|key| running.as_ref() == Some(key))
                })
                .map(|row| (slot, row))
        });
    let oracle = match chosen {
        Some((_, chosen)) => EffectiveKeepWarm {
            policy: chosen.policy,
            source: KeepWarmSource::Override {
                scope: chosen.scope.clone(),
                override_id: chosen.override_id.clone(),
                model: chosen.model.clone(),
            },
            session_toggle_enabled: true,
        },
        None => EffectiveKeepWarm {
            policy: compiled_keep_warm_default(&asking.harness),
            source: KeepWarmSource::CompiledDefault,
            session_toggle_enabled: true,
        },
    };
    assert_eq!(resolved, oracle);
    assert_eq!(
        resolve_keep_warm(&asking, &candidates, true).unwrap(),
        resolved,
        "resolution is repeatable"
    );
    let winner = chosen.map_or(PRECEDENCE.len(), |(slot, _)| slot);
    reach.mark(PRECEDENCE_REACH[winner]);
}

#[hegel::test(test_cases = 200)]
fn two_overrides_for_one_scope_harness_and_model_are_refused_wherever_they_sit(
    case: hegel::TestCase,
) {
    let running = model("gpt-5");
    let asking = subject_running(
        harness(case.draw(gs::integers::<u8>())),
        Some(running.clone()),
    );
    let (duplicated, model_specific) =
        PRECEDENCE[case.draw(gs::integers::<usize>().max_value(PRECEDENCE.len() - 1))];
    let slot_model = model_specific.then(|| running.clone());
    let mut candidates = vec![
        override_for(
            asking.scope(duplicated),
            asking.harness.clone(),
            slot_model.clone(),
            draw_policy(&case),
            1,
        ),
        override_for(
            asking.scope(duplicated),
            asking.harness.clone(),
            slot_model,
            draw_policy(&case),
            2,
        ),
    ];
    // A narrower override does not hide the corrupt pair.
    for (n, (kind, other_model_specific)) in (3_u64..).zip(PRECEDENCE) {
        if (kind, other_model_specific) != (duplicated, model_specific) && case.draw(gs::booleans())
        {
            candidates.push(override_for(
                asking.scope(kind),
                asking.harness.clone(),
                other_model_specific.then(|| running.clone()),
                draw_policy(&case),
                n,
            ));
        }
    }
    let count = candidates.len();
    let rotation = case.draw(gs::integers::<usize>().max_value(count));
    candidates.rotate_left(rotation.min(count));

    assert_eq!(
        resolve_keep_warm(&asking, &candidates, case.draw(gs::booleans())),
        Err(KeepWarmConflict {
            scope: duplicated,
            model_specific
        })
    );
}

#[hegel::test(test_cases = 300)]
fn a_cadence_exists_exactly_inside_its_bounds(case: hegel::TestCase) {
    let minutes = case.draw(gs::integers::<u16>());
    let hours = case.draw(gs::integers::<u16>());
    let built = KeepWarmCadence::new(minutes, hours);
    match (
        KEEP_WARM_EVERY_MINUTES.contains(&minutes),
        KEEP_WARM_MAX_PINGS.contains(&hours),
    ) {
        (true, true) => {
            let cadence = built.unwrap();
            assert_eq!(
                (cadence.every_minutes(), cadence.max_pings()),
                (minutes, hours)
            );
        }
        (false, _) => assert_eq!(built, Err(KeepWarmCadenceRefusal::EveryMinutesOutOfRange)),
        (true, false) => assert_eq!(built, Err(KeepWarmCadenceRefusal::MaxPingsOutOfRange)),
    }
}

#[test]
fn compiled_defaults_warm_claude_and_antigravity() {
    assert_eq!(
        compiled_keep_warm_default(&HarnessKind::Claude),
        KeepWarmPolicy::Enabled(KeepWarmCadence::new(55, 3).unwrap())
    );
    assert_eq!(
        compiled_keep_warm_default(&HarnessKind::Antigravity),
        KeepWarmPolicy::Enabled(KeepWarmCadence::new(23, 2).unwrap())
    );
    assert_eq!(
        compiled_keep_warm_default(&HarnessKind::Cursor),
        KeepWarmPolicy::Disabled
    );
    assert_eq!(
        compiled_keep_warm_default(&HarnessKind::Codex),
        KeepWarmPolicy::Disabled
    );
}

#[test]
fn a_model_override_applies_only_to_a_session_reporting_that_model() {
    let warm = KeepWarmPolicy::Enabled(KeepWarmCadence::new(20, 2).unwrap());
    let cursor_on_gpt = subject_running(HarnessKind::Cursor, Some(model("gpt-5")));
    let machine_gpt_on = override_for(
        cursor_on_gpt.scope(KeepWarmScopeKind::Machine),
        HarnessKind::Cursor,
        Some(model("GPT-5")),
        warm,
        1,
    );
    let candidates = [machine_gpt_on.clone()];

    let on_gpt = resolve_keep_warm(&cursor_on_gpt, &candidates, true).unwrap();
    let on_other = resolve_keep_warm(
        &subject_running(HarnessKind::Cursor, Some(model("composer-1"))),
        &candidates,
        true,
    )
    .unwrap();
    let unknown = resolve_keep_warm(&subject(HarnessKind::Cursor), &candidates, true).unwrap();

    assert_eq!(on_gpt.policy, warm);
    assert_eq!(
        on_gpt.source,
        KeepWarmSource::Override {
            scope: machine_gpt_on.scope,
            override_id: machine_gpt_on.override_id,
            model: Some(model("gpt-5")),
        }
    );
    for other in [on_other, unknown] {
        assert_eq!(other.policy, KeepWarmPolicy::Disabled);
        assert_eq!(other.source, KeepWarmSource::CompiledDefault);
    }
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
        resolve_keep_warm(&claude, &[org_on, session_off], true)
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
    let resolved = resolve_keep_warm(&codex, std::slice::from_ref(&machine_on), true).unwrap();
    assert_eq!(resolved.policy, warm);
    assert_eq!(
        resolved.source,
        KeepWarmSource::Override {
            scope: machine_on.scope,
            override_id: machine_on.override_id,
            model: None,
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

#[test]
fn every_explicit_override_survives_a_change_in_compiled_default() {
    let enabled = KeepWarmPolicy::Enabled(KeepWarmCadence::new(23, 2).unwrap());
    let asking = subject_running(HarnessKind::Antigravity, Some(model("gemini")));
    for (kind, specific) in PRECEDENCE {
        for policy in [enabled, KeepWarmPolicy::Disabled] {
            let row = override_for(
                asking.scope(kind),
                HarnessKind::Antigravity,
                specific.then(|| model("gemini")),
                policy,
                1,
            );
            for default in [enabled, KeepWarmPolicy::Disabled] {
                let (actual, source) =
                    resolve_inherited(&asking, std::slice::from_ref(&row), default).unwrap();
                assert_eq!(actual, policy);
                assert!(
                    matches!(source,KeepWarmSource::Override{override_id,..} if override_id==row.override_id)
                );
                assert_eq!(
                    resolve_inherited(&asking, &[], default).unwrap(),
                    (default, KeepWarmSource::CompiledDefault)
                );
            }
        }
    }
}
