use super::{CentralOrganizationIdentity, MigrateGateState, StampedOrgCacheState, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use hegel::{Hegel, Settings, generators as gs};
use std::collections::BTreeSet;

fn organizations() -> [OrganizationId; 2] {
    [
        "019f0000-0000-7000-8000-00000000d201",
        "019f0000-0000-7000-8000-00000000d299",
    ]
    .map(|id| id.to_owned().try_into().unwrap())
}

#[test]
fn failed_migration_and_unprovisioned_read_both_leave_the_next_request_cold() {
    let mut migration = MigrateGateState::default();
    let mut stamp = StampedOrgCacheState::default();
    let [expected, other] = organizations();

    assert_eq!(
        migration.record_attempt(Err(StoreFailure::Unavailable)),
        Err(StoreFailure::Unavailable)
    );
    assert!(stamp.observe(&expected, CentralOrganizationIdentity::Unprovisioned));
    assert!(!migration.is_migrated());
    assert_eq!(stamp.cached_match(&expected), None);

    migration.record_attempt(Ok(())).unwrap();
    assert!(stamp.observe(
        &expected,
        CentralOrganizationIdentity::Stamped {
            organization_id: expected.clone(),
        }
    ));
    assert!(migration.is_migrated());
    assert_eq!(stamp.cached_match(&other), Some(false));
    assert_eq!(stamp.cached_match(&expected), Some(true));
}

#[test]
fn migration_is_required_until_the_first_success_since_invalidation() {
    let mut reached = BTreeSet::new();
    Hegel::new(|case| {
        let mut gate = MigrateGateState::default();
        let mut last_success = None;
        let mut last_reset = None;
        let operations = case.draw(gs::vecs(gs::integers::<u8>().max_value(3)));
        assert!(!gate.is_migrated());
        for (step, operation) in operations.into_iter().enumerate() {
            match operation {
                0 => {
                    reached.insert("reset");
                    gate.invalidate();
                    last_reset = Some(step);
                }
                1 => {
                    reached.insert("success");
                    gate.record_attempt(Ok(())).unwrap();
                    last_success = Some(step);
                }
                _ => {
                    reached.insert(if gate.is_migrated() {
                        "warm error"
                    } else {
                        "cold error"
                    });
                    let failure = if operation == 2 {
                        StoreFailure::AnswerLost
                    } else {
                        StoreFailure::Unavailable
                    };
                    assert_eq!(gate.record_attempt(Err(failure.clone())), Err(failure));
                }
            }
            assert_eq!(gate.is_migrated(), last_success > last_reset);
        }
    })
    .settings(Settings::new().test_cases(300).seed(Some(16701)))
    .run();
    eprintln!("migration coverage {reached:?}");
    assert_eq!(
        reached,
        BTreeSet::from(["reset", "success", "warm error", "cold error"])
    );
}

#[test]
fn only_a_matching_durable_stamp_can_satisfy_subsequent_checks() {
    let ids = organizations();
    let mut reached = BTreeSet::new();
    Hegel::new(|case| {
        let mut cache = StampedOrgCacheState::default();
        // The oracle records the index of the last admitted stamp, independent of the ID value.
        let mut admitted = None;
        let mut invalidated = false;
        let operations = case.draw(gs::vecs(gs::integers::<u8>().max_value(6)));
        for operation in operations {
            if operation == 6 {
                invalidated |= admitted.is_some();
                admitted = None;
                cache.invalidate();
            } else {
                let index = usize::from(operation % 2);
                let expected = &ids[index];
                let cached = cache.cached_match(expected);
                assert_eq!(cached, admitted.map(|saved| saved == index));
                if let Some(matches) = cached {
                    reached.insert(if matches { "hit" } else { "denied hit" });
                } else {
                    if invalidated {
                        reached.insert("reload");
                        invalidated = false;
                    }
                    let identity = match operation / 2 {
                        0 => {
                            reached.insert("unprovisioned");
                            CentralOrganizationIdentity::Unprovisioned
                        }
                        1 => {
                            reached.insert("match");
                            admitted = Some(index);
                            CentralOrganizationIdentity::Stamped {
                                organization_id: expected.clone(),
                            }
                        }
                        _ => {
                            reached.insert("mismatch");
                            CentralOrganizationIdentity::Stamped {
                                organization_id: ids[1 - index].clone(),
                            }
                        }
                    };
                    assert_eq!(cache.observe(expected, identity), operation < 4);
                }
            }
            for (index, id) in ids.iter().enumerate() {
                assert_eq!(cache.cached_match(id), admitted.map(|saved| saved == index));
            }
        }
    })
    .settings(Settings::new().test_cases(300).seed(Some(16702)))
    .run();
    eprintln!("stamp coverage {reached:?}");
    assert_eq!(
        reached,
        BTreeSet::from([
            "unprovisioned",
            "match",
            "mismatch",
            "hit",
            "denied hit",
            "reload"
        ])
    );
}
