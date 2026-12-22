use super::*;
use crate::test_support::{campaign, check_table};
use ExtensionProjection as S;
use ProjectionEvent as E;
use WorkspaceExtensionProjectionMachine as Machine;
use hegel::generators as gs;

#[test]
fn table_includes_no_op_drift_failure_and_retry() {
    check_table::<Machine>(
        &[
            S::Unprojected,
            S::Syncing {
                target_revision: 1,
                digest: "a".into(),
            },
            S::Projected {
                revision: 1,
                digest: "a".into(),
            },
            S::DriftDetected {
                expected_revision: 1,
                expected_digest: "a".into(),
                observed_digest: "b".into(),
            },
            S::ProjectionFailed {
                target_revision: 1,
                expected_digest: "a".into(),
            },
        ],
        &[
            E::ApplyBundle(1, "a".into()),
            E::ApplyBundle(1, "b".into()),
            E::ApplyBundle(2, "b".into()),
            E::Observed {
                revision: 1,
                digest: "a".into(),
            },
            E::Observed {
                revision: 1,
                digest: "b".into(),
            },
            E::Failed { revision: 1 },
        ],
    );
}

#[test]
fn generated_bundles_only_write_when_projection_is_needed() {
    campaign(
        &[
            "unprojected",
            "syncing",
            "projected",
            "drift",
            "failed",
            "repeat",
            "stale",
            "conflict",
            "not_allowed",
            "retry",
            "conflict_syncing",
            "conflict_drift",
            "conflict_failed",
            "retry_failed",
        ],
        |case, reach| {
            let mut state = S::Unprojected;
            let mut revision = case.draw(gs::integers::<u64>().max_value(100_000));
            assert!(matches!(
                Machine::transition(&state, E::Failed { revision }),
                Err(TransitionError::NotAllowed { .. })
            ));
            reach.mark("not_allowed");
            reach.mark("unprojected");
            for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(10)) {
                revision += 1;
                let digest = case.draw(gs::integers::<u64>()).to_string();
                let apply = E::ApplyBundle(revision, digest.clone());
                let (pending, initial_writes) = Machine::transition(&state, apply.clone()).unwrap();
                assert_eq!(
                    pending,
                    S::Syncing {
                        target_revision: revision,
                        digest: digest.clone()
                    }
                );
                assert_eq!(
                    initial_writes,
                    [ProjectionEffect::WriteBundle {
                        revision,
                        digest: digest.clone()
                    }]
                );
                reach.mark("syncing");
                let assert_conflict = |state: &S| {
                    assert_eq!(
                        Machine::transition(state, E::ApplyBundle(revision, "changed".into())),
                        Err(TransitionError::Domain(AccountRefusal::ConflictingRevision))
                    )
                };
                assert_conflict(&pending);
                reach.mark("conflict_syncing");
                assert_eq!(
                    Machine::transition(
                        &pending,
                        E::Failed {
                            revision: revision - 1
                        }
                    ),
                    Err(TransitionError::Stale)
                );
                reach.mark("stale");
                let observed = E::Observed {
                    revision,
                    digest: digest.clone(),
                };
                let (projected, effects) = Machine::transition(&pending, observed).unwrap();
                assert!(effects.is_empty());
                assert_eq!(
                    projected,
                    S::Projected {
                        revision,
                        digest: digest.clone()
                    }
                );
                reach.mark("projected");
                assert_eq!(
                    Machine::transition(&projected, apply.clone()),
                    Ok((projected.clone(), vec![]))
                );
                reach.mark("repeat");
                assert_conflict(&projected);
                reach.mark("conflict");
                state = projected;
                if case.draw(gs::booleans()) {
                    state = Machine::transition(
                        &state,
                        E::Observed {
                            revision,
                            digest: "changed".into(),
                        },
                    )
                    .unwrap()
                    .0;
                    assert_eq!(
                        state,
                        S::DriftDetected {
                            expected_revision: revision,
                            expected_digest: digest.clone(),
                            observed_digest: "changed".into()
                        }
                    );
                    reach.mark("drift");
                    assert_conflict(&state);
                    reach.mark("conflict_drift");
                    let (retry, writes) = Machine::transition(&state, apply.clone()).unwrap();
                    assert_eq!(retry, pending);
                    assert_eq!(writes, initial_writes);
                    reach.mark("retry");
                    state = Machine::transition(&retry, E::Failed { revision })
                        .unwrap()
                        .0;
                    assert_eq!(
                        state,
                        S::ProjectionFailed {
                            target_revision: revision,
                            expected_digest: digest
                        }
                    );
                    reach.mark("failed");
                    assert_conflict(&state);
                    reach.mark("conflict_failed");
                    let (retry, writes) = Machine::transition(&state, apply).unwrap();
                    assert_eq!(retry, pending);
                    assert_eq!(writes, initial_writes);
                    reach.mark("retry_failed");
                }
            }
        },
    );
}
