use super::{MAX_SAFE_INTEGER, MembershipGeneration, MembershipGenerationError};

#[test]
fn stored_generations_outside_the_safe_range_are_corrupt() {
    let max = i64::try_from(MAX_SAFE_INTEGER).unwrap();
    for stored in [0, -1, i64::MIN, max + 1, i64::MAX] {
        assert_eq!(
            MembershipGeneration::from_stored(stored),
            Err(MembershipGenerationError::OutOfRange(stored)),
        );
    }
    assert_eq!(
        MembershipGeneration::from_stored(1),
        Ok(MembershipGeneration::FIRST)
    );
    assert_eq!(
        MembershipGeneration::from_stored(max).unwrap().get(),
        MAX_SAFE_INTEGER
    );
}

#[test]
fn the_last_safe_generation_cannot_be_reactivated() {
    let last = MembershipGeneration::from_stored(i64::try_from(MAX_SAFE_INTEGER).unwrap()).unwrap();
    assert_eq!(last.next(), Err(MembershipGenerationError::Exhausted));
}

/// Every in-range stored value round-trips, and reactivation strictly increases
/// it by one until exhaustion, so a re-added member never reuses an incarnation.
#[hegel::test(test_cases = 300)]
fn stored_generations_round_trip_and_reactivation_strictly_increases(case: hegel::TestCase) {
    use hegel::generators as gs;
    let max = i64::try_from(MAX_SAFE_INTEGER).unwrap();
    let stored = case.draw(gs::integers::<i64>().min_value(-2).max_value(max + 2));
    let Ok(generation) = MembershipGeneration::from_stored(stored) else {
        assert!(
            stored < 1 || stored.cast_unsigned() > MAX_SAFE_INTEGER,
            "{stored}"
        );
        return;
    };
    assert_eq!(generation.to_stored(), stored);
    match generation.next() {
        Ok(next) => {
            assert_eq!(next.get(), generation.get() + 1);
            assert!(next > generation);
            assert_eq!(
                MembershipGeneration::from_stored(next.to_stored()),
                Ok(next)
            );
        }
        Err(exhausted) => {
            assert_eq!(exhausted, MembershipGenerationError::Exhausted);
            assert_eq!(generation.get(), MAX_SAFE_INTEGER);
        }
    }
}
