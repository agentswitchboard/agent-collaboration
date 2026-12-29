use std::{sync::atomic::Ordering::SeqCst, task::Poll};

use crate::{
    AccessRequest, ConditionalWrite, CredentialStoreError, EnrollmentEnd, LeaseConfigurationFault,
    LeaseUnavailable, StoredEnrollment,
};

use super::{Fixture, binding, expect_lease, generation, poll_once, refresh_secret};

#[test]
fn rotation_recovers_the_exact_binding_after_an_unknown_commit() {
    let fixture = Fixture::new();
    fixture
        .store
        .0
        .unknown_write_after_commit
        .store(true, SeqCst);
    let mut lease = std::pin::pin!(fixture.owner.lease(AccessRequest::Usable));

    expect_lease(poll_once(lease.as_mut()), 2, 1);
    assert_eq!(fixture.store.0.replace_calls.load(SeqCst), 1);
    assert_eq!(
        fixture.store.snapshot(),
        StoredEnrollment::Active(binding(2, 1))
    );
}

#[test]
fn rotation_reads_an_unchanged_generation_before_retrying_the_same_replace() {
    let fixture = Fixture::new();
    fixture
        .store
        .0
        .unknown_write_before_commit
        .store(true, SeqCst);
    let mut lease = std::pin::pin!(fixture.owner.lease(AccessRequest::Usable));
    let first = poll_once(lease.as_mut());

    assert!(fixture.store.0.read_calls.load(SeqCst) >= 2);
    if first.is_pending() {
        fixture.advance(1);
        expect_lease(poll_once(lease.as_mut()), 2, 1);
    } else {
        expect_lease(first, 2, 1);
    }
    assert_eq!(fixture.store.0.replace_calls.load(SeqCst), 2);
    assert_eq!(fixture.server.sent(), vec![refresh_secret(0)]);
}

#[test]
fn rotation_retries_a_timed_out_read_before_writing_again() {
    let fixture = Fixture::new();
    fixture.store.0.hold_write.store(true, SeqCst);
    let mut lease = std::pin::pin!(fixture.owner.lease(AccessRequest::Usable));
    assert!(poll_once(lease.as_mut()).is_pending());
    fixture.store.0.hold_read.store(true, SeqCst);

    fixture.advance(4);
    assert!(poll_once(lease.as_mut()).is_pending());
    assert_eq!(fixture.store.0.read_calls.load(SeqCst), 2);

    fixture.advance(1);
    assert!(poll_once(lease.as_mut()).is_pending());
    assert_eq!(fixture.store.0.replace_calls.load(SeqCst), 1);
    assert_eq!(fixture.store.0.marker_calls.load(SeqCst), 0);
    assert_eq!(
        fixture.store.snapshot(),
        StoredEnrollment::Active(binding(1, 0))
    );
    fixture.store.0.hold_write.store(false, SeqCst);
    fixture.store.0.hold_read.store(false, SeqCst);
    fixture.advance(1);
    assert!(poll_once(lease.as_mut()).is_pending());
    assert_eq!(fixture.store.0.read_calls.load(SeqCst), 3);
    assert_eq!(fixture.store.0.replace_calls.load(SeqCst), 1);
    fixture.advance(2);
    expect_lease(poll_once(lease.as_mut()), 2, 1);
    assert_eq!(fixture.server.sent(), vec![refresh_secret(0)]);
}

#[test]
fn a_locked_store_recovers_after_a_minute_without_a_second_refresh() {
    let fixture = Fixture::with_grant_lifetime(std::time::Duration::from_secs(120));
    let store = &fixture.store.0;
    store.hold_write.store(true, SeqCst);
    let mut lease = std::pin::pin!(fixture.owner.lease(AccessRequest::Usable));
    for (attempt, pause) in (1..).zip([1, 2, 4, 8, 16, 5]) {
        assert!(poll_once(lease.as_mut()).is_pending());
        assert_eq!(store.replace_calls.load(SeqCst), attempt);
        fixture.advance(4);
        assert!(poll_once(lease.as_mut()).is_pending());
        assert_eq!(store.read_calls.load(SeqCst), attempt + 1);
        fixture.advance(pause);
    }
    // At 60 seconds there are 25 seconds left in the capped pause.
    store.hold_write.store(false, SeqCst);
    assert!(poll_once(lease.as_mut()).is_pending());
    fixture.advance(25);
    expect_lease(poll_once(lease.as_mut()), 2, 1);
    assert_eq!(store.replace_calls.load(SeqCst), 7);
    assert_eq!(
        fixture.store.snapshot(),
        StoredEnrollment::Active(binding(2, 1))
    );
    assert_eq!(fixture.server.sent(), vec![refresh_secret(0)]);
}

#[test]
fn a_minute_of_failed_reads_after_write_timeout_recovers_both_commit_outcomes() {
    for landed in [true, false] {
        let fixture = Fixture::with_grant_lifetime(std::time::Duration::from_secs(120));
        let store = &fixture.store.0;
        if landed {
            store.hold_write_ack_generation.store(2, SeqCst);
        } else {
            store.hold_write.store(true, SeqCst);
        }
        let mut lease = std::pin::pin!(fixture.owner.lease(AccessRequest::Usable));
        assert!(poll_once(lease.as_mut()).is_pending());
        store.fail_read.store(true, SeqCst);
        fixture.advance(4);
        for (reads, delay) in (2..).zip([1, 2, 4, 8, 16, 29]) {
            assert!(poll_once(lease.as_mut()).is_pending());
            assert_eq!(store.read_calls.load(SeqCst), reads);
            assert_eq!(store.replace_calls.load(SeqCst), 1);
            fixture.advance(delay);
        }
        assert!(poll_once(lease.as_mut()).is_pending());
        store.fail_read.store(false, SeqCst);
        store.hold_write.store(false, SeqCst);
        store.hold_write_ack_generation.store(0, SeqCst);
        fixture.advance(1);
        if !landed {
            assert!(poll_once(lease.as_mut()).is_pending());
            assert_eq!(store.read_calls.load(SeqCst), 8);
            assert_eq!(store.replace_calls.load(SeqCst), 1);
            fixture.advance(30);
        }
        expect_lease(poll_once(lease.as_mut()), 2, 1);
        assert_eq!(store.replace_calls.load(SeqCst), if landed { 1 } else { 2 });
        assert_eq!(
            fixture.store.snapshot(),
            StoredEnrollment::Active(binding(2, 1))
        );
        assert_eq!(fixture.server.sent(), vec![refresh_secret(0)]);
    }
}

#[test]
fn a_second_caller_resumes_the_pending_save_after_the_first_caller_drops() {
    let fixture = Fixture::new();
    fixture.store.0.fail_write.store(true, SeqCst);
    {
        let mut first = std::pin::pin!(fixture.owner.lease(AccessRequest::Usable));
        assert!(poll_once(first.as_mut()).is_pending());
        assert_eq!(fixture.store.0.replace_calls.load(SeqCst), 1);
    }
    fixture.advance(6);
    fixture.store.0.fail_write.store(false, SeqCst);
    let key = binding(1, 0).key();
    let mut second = std::pin::pin!(fixture.owner.lease_for(&key, AccessRequest::Usable));
    expect_lease(poll_once(second.as_mut()), 2, 1);
    assert_eq!(
        fixture.store.snapshot(),
        StoredEnrollment::Active(binding(2, 1))
    );
    assert_eq!(fixture.server.sent(), vec![refresh_secret(0)]);
}

#[test]
fn a_replacement_enrollment_wins_during_rotation_backoff() {
    let fixture = Fixture::new();
    let key = binding(1, 0).key();
    fixture.store.0.fail_write.store(true, SeqCst);
    let mut lease = std::pin::pin!(fixture.owner.lease_for(&key, AccessRequest::Usable));
    assert!(poll_once(lease.as_mut()).is_pending());
    let mut successor = binding(2, 7);
    successor.credential.enrollment_id = "019a0000-0000-7000-8000-000000000008".parse().unwrap();
    let saved = StoredEnrollment::Active(successor);
    assert_eq!(
        fixture.store.write(generation(1), saved.clone()),
        ConditionalWrite::Applied
    );
    fixture.store.0.fail_write.store(false, SeqCst);
    fixture.advance(1);
    assert_eq!(
        poll_once(lease.as_mut()),
        Poll::Ready(Err(LeaseUnavailable::DifferentEnrollment))
    );
    assert_eq!(fixture.store.snapshot(), saved);
    assert_eq!(fixture.server.sent(), vec![refresh_secret(0)]);
}

#[test]
fn a_lock_timeout_backs_off_without_submitting_a_write() {
    let fixture = Fixture::new();
    fixture.server.block.store(true, SeqCst);
    let mut lease = std::pin::pin!(fixture.owner.lease(AccessRequest::Usable));
    assert!(poll_once(lease.as_mut()).is_pending());
    let guard = fixture.owner.state.try_lock().expect("hold admission");
    fixture.server.block.store(false, SeqCst);
    assert!(poll_once(lease.as_mut()).is_pending());
    fixture.advance(4);
    assert!(poll_once(lease.as_mut()).is_pending());
    drop(guard);
    assert!(poll_once(lease.as_mut()).is_pending());
    assert_eq!(fixture.store.0.replace_calls.load(SeqCst), 0);
    fixture.advance(1);
    expect_lease(poll_once(lease.as_mut()), 2, 1);
    assert_eq!(fixture.server.sent(), vec![refresh_secret(0)]);
}

#[test]
fn rotation_does_not_claim_a_different_credential_at_the_attempted_generation() {
    let fixture = Fixture::new();
    fixture.store.0.hold_write.store(true, SeqCst);
    let mut lease = std::pin::pin!(fixture.owner.lease(AccessRequest::Usable));
    assert!(poll_once(lease.as_mut()).is_pending());
    assert_eq!(
        fixture
            .store
            .write(generation(1), StoredEnrollment::Active(binding(2, 7))),
        ConditionalWrite::Applied
    );

    fixture.advance(4);
    assert_eq!(
        poll_once(lease.as_mut()),
        Poll::Ready(Err(LeaseUnavailable::Ended {
            why: EnrollmentEnd::RefreshRefused
        }))
    );
    assert_eq!(
        fixture.server.sent(),
        vec![refresh_secret(0), refresh_secret(7)]
    );
}

#[test]
fn ending_recovers_remove_before_trying_the_marker() {
    let fixture = Fixture::new();
    let key = fixture.store.snapshot().key().expect("enrolled identity");
    fixture.store.0.hold_remove_ack.store(true, SeqCst);
    let mut ending = std::pin::pin!(fixture.owner.end_enrollment(&key, EnrollmentEnd::Revoked));
    assert!(poll_once(ending.as_mut()).is_pending());

    fixture.advance(1);
    assert_eq!(
        poll_once(ending.as_mut()),
        Poll::Ready(Ok(ConditionalWrite::Applied))
    );
    assert_eq!(fixture.store.0.marker_calls.load(SeqCst), 0);
    assert_eq!(
        fixture.store.snapshot(),
        StoredEnrollment::Ended {
            generation: generation(2),
            key: key.clone(),
            why: EnrollmentEnd::Revoked,
            deployment: binding(1, 0).context.deployment,
        }
    );
}

#[test]
fn ending_does_not_submit_a_marker_while_the_remove_remains_unresolved() {
    let fixture = Fixture::new();
    let key = fixture.store.snapshot().key().expect("enrolled identity");
    fixture.store.0.hold_remove.store(true, SeqCst);
    let mut ending = std::pin::pin!(fixture.owner.end_enrollment(&key, EnrollmentEnd::Revoked));
    assert!(poll_once(ending.as_mut()).is_pending());
    fixture.store.0.hold_read.store(true, SeqCst);

    fixture.advance(1);
    assert!(poll_once(ending.as_mut()).is_pending());
    assert_eq!(fixture.store.0.read_calls.load(SeqCst), 2);
    assert_eq!(fixture.store.0.marker_calls.load(SeqCst), 0);
    fixture.advance(1);
    assert_eq!(
        poll_once(ending.as_mut()),
        Poll::Ready(Err(CredentialStoreError::CleanupTimedOut))
    );
    assert_eq!(
        fixture.store.snapshot(),
        StoredEnrollment::Active(binding(1, 0))
    );
}

#[test]
fn maximum_active_generation_can_end_without_spending_another_refresh() {
    let fixture = Fixture::new();
    let last_active = u64::try_from(i64::MAX).expect("SQLite maximum") - 1;
    let active = binding(last_active, 0);
    let key = active.key();
    *fixture.store.0.saved.lock().expect("fake store") = StoredEnrollment::Active(active);

    assert_eq!(
        poll_once(std::pin::pin!(fixture.owner.lease(AccessRequest::Usable))),
        Poll::Ready(Err(LeaseConfigurationFault::GenerationExhausted.into()))
    );
    assert!(fixture.server.sent().is_empty());
    assert_eq!(
        poll_once(std::pin::pin!(
            fixture.owner.end_enrollment(&key, EnrollmentEnd::Revoked)
        )),
        Poll::Ready(Ok(ConditionalWrite::Applied))
    );
    assert_eq!(
        fixture.store.snapshot(),
        StoredEnrollment::Ended {
            generation: generation(last_active + 1),
            key,
            why: EnrollmentEnd::Revoked,
            deployment: binding(last_active, 0).context.deployment,
        }
    );
}

#[test]
fn a_lease_after_enrollment_replacement_carries_the_new_key() {
    let fixture = Fixture::new();
    let original = fixture.store.snapshot().key().expect("original enrollment");
    let first = poll_once(std::pin::pin!(fixture.owner.lease(AccessRequest::Usable)));
    assert!(matches!(first, Poll::Ready(Ok(lease)) if lease.key == original));

    let mut replacement = binding(3, 1);
    replacement.credential.enrollment_id = "019a0000-0000-7000-8000-000000000010"
        .parse()
        .expect("replacement enrollment");
    let replacement_key = replacement.key();
    assert_eq!(
        fixture
            .store
            .write(generation(2), StoredEnrollment::Active(replacement)),
        ConditionalWrite::Applied
    );

    let next = poll_once(std::pin::pin!(fixture.owner.lease(AccessRequest::Usable)));
    assert!(matches!(
        next,
        Poll::Ready(Ok(lease)) if lease.key == replacement_key
            && lease.binding_generation == generation(4)
    ));
}

#[test]
fn later_durable_ending_is_confirmed_after_remove_timeout() {
    exercise_later_durable_ending(false);
}

#[test]
fn later_durable_ending_is_confirmed_after_unknown_remove_result() {
    exercise_later_durable_ending(true);
}

fn exercise_later_durable_ending(unknown: bool) {
    for (same_key, same_reason) in [(true, true), (false, true), (true, false)] {
        let fixture = Fixture::new();
        let original = fixture.store.snapshot().key().expect("enrolled key");
        fixture.store.0.hold_remove.store(true, SeqCst);
        let mut ending = std::pin::pin!(
            fixture
                .owner
                .end_enrollment(&original, EnrollmentEnd::Revoked)
        );
        assert!(poll_once(ending.as_mut()).is_pending());

        let mut successor = binding(2, 1);
        if !same_key {
            successor.credential.enrollment_id =
                "019a0000-0000-7000-8000-000000000008".parse().unwrap();
        }
        assert_eq!(
            fixture
                .store
                .write(generation(1), StoredEnrollment::Active(successor)),
            ConditionalWrite::Applied
        );
        let recorded = if same_reason {
            EnrollmentEnd::Revoked
        } else {
            EnrollmentEnd::Inactive
        };
        assert_eq!(
            fixture.store.end(generation(2), recorded),
            ConditionalWrite::Applied
        );
        let saved = fixture.store.snapshot();
        if unknown {
            fixture.store.0.unknown_remove.store(true, SeqCst);
            fixture.store.0.hold_remove.store(false, SeqCst);
        }
        fixture.advance(1);

        let expected = if same_key && same_reason {
            Ok(ConditionalWrite::Applied)
        } else {
            Err(CredentialStoreError::CleanupTimedOut)
        };
        assert_eq!(poll_once(ending.as_mut()), Poll::Ready(expected));
        assert_eq!(fixture.store.0.marker_calls.load(SeqCst), 0);
        assert_eq!(fixture.store.snapshot(), saved);
    }
}
#[tokio::test]
async fn retired_rotation_does_not_restore_a_replaced_enrollment_after_caller_abort() {
    let fixture = Fixture::new();
    let owner = fixture
        .owner
        .clone()
        .with_rotation_supervisor(tokio::runtime::Handle::current());
    fixture.store.0.fail_write.store(true, SeqCst);
    let caller = owner.clone();
    let lease = tokio::spawn(async move { caller.lease(AccessRequest::Usable).await });
    for seconds in [1, 2, 4, 8] {
        use router_clock::RuntimeClock;
        let delay = std::time::Duration::from_secs(seconds);
        fixture
            .clock
            .not_due_check_now(fixture.clock.monotonic_now().after(delay))
            .await;
        if seconds == 1 {
            lease.abort();
        }
        if seconds != 8 {
            fixture.advance(seconds);
        }
    }
    assert!(lease.await.unwrap_err().is_cancelled());
    let old = binding(1, 0).key();
    owner
        .retirement_fence()
        .request_definitive(&old, EnrollmentEnd::Revoked);
    let mut replacement = binding(2, 1);
    replacement.credential.enrollment_id = "019a0000-0000-7000-8000-000000000008".parse().unwrap();
    let successor = replacement.key();
    assert_eq!(
        fixture
            .store
            .write(generation(1), StoredEnrollment::Active(replacement.clone())),
        ConditionalWrite::Applied
    );
    fixture.store.0.fail_write.store(false, SeqCst);
    let flight = owner
        .state
        .lock()
        .await
        .flight
        .as_ref()
        .unwrap()
        .future
        .clone();
    fixture.advance(8);
    let _ = flight.await;
    assert_eq!(
        fixture.store.snapshot(),
        StoredEnrollment::Active(replacement)
    );
    assert_eq!(fixture.server.sent(), vec![refresh_secret(0)]);
    assert_eq!(fixture.store.0.replace_calls.load(SeqCst), 4);
    assert_eq!(
        owner
            .lease_for(&successor, AccessRequest::Usable)
            .await
            .unwrap()
            .key,
        successor
    );
    assert_eq!(
        fixture.server.sent(),
        vec![refresh_secret(0), refresh_secret(1)]
    );
    owner.shutdown().await;
}
