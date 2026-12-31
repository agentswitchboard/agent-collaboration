//! What the refresh owner logs when a step of the saved machine login fails.

use std::{sync::atomic::Ordering::SeqCst, task::Poll};

use crate::{AccessRequest, ConditionalWrite, CredentialStoreError, EnrollmentEnd};

use captured_log::CapturedLog;

use super::{
    Fixture, LeaseUnavailable, access_secret, binding, expect_lease, poll_once, refresh_secret,
};

#[path = "../tests/integration/captured_log.rs"]
mod captured_log;

const READ: CredentialStoreError = CredentialStoreError::Read;
const DECODE: CredentialStoreError = CredentialStoreError::Decode;

fn line(step: &str, failure_kind: &str) -> String {
    format!(
        "{step} enrollment_id={} failure_kind={failure_kind}",
        binding(1, 0).credential.enrollment_id
    )
}

fn assert_no_secret_logged(log: &CapturedLog) {
    let secrets: Vec<_> = (0..=2)
        .flat_map(|revision| [refresh_secret(revision), access_secret(revision)])
        .collect();
    let named: Vec<_> = secrets
        .iter()
        .map(|secret| ("a login's token", secret.expose_secret()))
        .collect();
    log.assert_free_of(&named);
}

#[test]
fn a_rotation_that_is_not_saved_logs_which_part_failed() {
    let log = CapturedLog::install_for_process();
    let mut expected = Vec::new();
    for (error, kind) in [
        (CredentialStoreError::Encode, "encode_error"),
        (CredentialStoreError::Replace, "storage_error"),
    ] {
        let fixture = Fixture::new();
        fixture.store.0.fail_write.store(true, SeqCst);
        *fixture.store.0.fails_with.lock().expect("fake store") = Some(error);
        let mut lease = std::pin::pin!(fixture.owner.lease(AccessRequest::Usable));
        assert!(poll_once(lease.as_mut()).is_pending());
        expected.push(line("machine_save_rotation", kind));
        fixture.store.0.fail_write.store(false, SeqCst);
        fixture.advance(1);
        expect_lease(poll_once(lease.as_mut()), 2, 1);
    }

    // The store does not answer in time.
    let fixture = Fixture::new();
    fixture.store.0.hold_write.store(true, SeqCst);
    let mut lease = std::pin::pin!(fixture.owner.lease(AccessRequest::Usable));
    assert!(poll_once(lease.as_mut()).is_pending());
    fixture.advance(4);
    assert!(poll_once(lease.as_mut()).is_pending());
    expected.push(line("machine_save_rotation", "storage_error"));

    // Another task keeps the owner's lock.
    let fixture = Fixture::new();
    fixture.server.block.store(true, SeqCst);
    let mut lease = std::pin::pin!(fixture.owner.lease(AccessRequest::Usable));
    assert!(poll_once(lease.as_mut()).is_pending());
    let _held = fixture.owner.state.try_lock().expect("hold the lock");
    fixture.server.block.store(false, SeqCst);
    assert!(poll_once(lease.as_mut()).is_pending());
    fixture.advance(4);
    assert!(poll_once(lease.as_mut()).is_pending());
    expected.push(line("machine_save_rotation", "lock_error"));

    assert_eq!(log.steps(), expected);
    assert_no_secret_logged(&log);
}

#[test]
fn a_saved_login_that_cannot_be_read_logs_whether_it_was_read_or_decoded() {
    let log = CapturedLog::install_for_process();
    let mut expected = Vec::new();
    for (error, kind) in [(READ, "read_error"), (DECODE, "decode_error")] {
        // Before a refresh. Only a caller that names the enrollment can log it.
        let fixture = Fixture::new();
        fixture.store.0.fail_read.store(true, SeqCst);
        *fixture.store.0.fails_with.lock().expect("fake store") = Some(error);
        let unnamed = poll_once(std::pin::pin!(fixture.owner.lease(AccessRequest::Usable)));
        assert_eq!(unnamed, Poll::Ready(Err(error.into())));
        expected.push(format!("machine_reconcile_rotation failure_kind={kind}"));
        let key = binding(1, 0).key();
        let named = poll_once(std::pin::pin!(
            fixture.owner.lease_for(&key, AccessRequest::Usable)
        ));
        assert_eq!(named, Poll::Ready(Err(error.into())));
        expected.push(line("machine_reconcile_rotation", kind));
        assert!(fixture.server.sent().is_empty());

        // After a save whose result is unknown.
        let fixture = Fixture::new();
        fixture.store.0.hold_write.store(true, SeqCst);
        let mut lease = std::pin::pin!(fixture.owner.lease(AccessRequest::Usable));
        assert!(poll_once(lease.as_mut()).is_pending());
        fixture.store.0.fail_read.store(true, SeqCst);
        *fixture.store.0.fails_with.lock().expect("fake store") = Some(error);
        fixture.advance(4);
        assert!(poll_once(lease.as_mut()).is_pending());
        expected.push(line("machine_save_rotation", "storage_error"));
        expected.push(line("machine_reconcile_rotation", kind));
    }
    assert_eq!(log.steps(), expected);
    assert_no_secret_logged(&log);
}

#[test]
fn an_enrollment_that_cannot_be_retired_logs_which_part_failed() {
    let log = CapturedLog::install_for_process();
    let mut expected = Vec::new();
    let key = binding(1, 0).key();
    for (error, kind) in [(READ, "read_error"), (DECODE, "decode_error")] {
        let fixture = Fixture::new();
        fixture.store.0.fail_read.store(true, SeqCst);
        *fixture.store.0.fails_with.lock().expect("fake store") = Some(error);
        let ending = poll_once(std::pin::pin!(
            fixture.owner.end_enrollment(&key, EnrollmentEnd::Revoked)
        ));
        assert_eq!(ending, Poll::Ready(Err(error)));
        expected.push(line("machine_retire_enrollment", kind));
    }

    // Sign-in refuses the grant, and the store then keeps the refused login.
    let fixture = Fixture::new();
    fixture.server.revision.store(9, SeqCst);
    fixture.store.0.fail_remove.store(true, SeqCst);
    fixture.store.0.fail_marker.store(true, SeqCst);
    let refused = poll_once(std::pin::pin!(fixture.owner.lease(AccessRequest::Usable)));
    assert!(matches!(refused, Poll::Ready(Err(_))));
    expected.push(line("machine_retire_enrollment", "grant_refused"));
    // The removal, then the marker that should have stood in for it.
    expected.push(line("machine_retire_enrollment", "storage_error"));
    expected.push(line("machine_retire_enrollment", "storage_error"));

    // Another task keeps the owner's lock.
    let fixture = Fixture::new();
    let _held = fixture.owner.state.try_lock().expect("hold the lock");
    let mut ending = std::pin::pin!(fixture.owner.end_enrollment(&key, EnrollmentEnd::Revoked));
    assert!(poll_once(ending.as_mut()).is_pending());
    fixture.advance(2);
    assert_eq!(
        poll_once(ending.as_mut()),
        Poll::Ready(Err(CredentialStoreError::CleanupTimedOut))
    );
    expected.push(line("machine_retire_enrollment", "lock_error"));

    assert_eq!(log.steps(), expected);
    assert_no_secret_logged(&log);
}

/// A supervisor retires the refused login, and the caller only reads what is saved now.
#[test]
fn a_refused_login_whose_last_read_gives_no_answer_logs_that_read_once() {
    let log = CapturedLog::install_for_process();
    let mut expected = Vec::new();
    let key = binding(1, 0).key();
    for (unreadable, logged) in [(None, "storage_error"), (Some(READ), "read_error")] {
        let fixture = Fixture::new();
        fixture.owner.supervise_retirement();
        fixture.server.revision.store(9, SeqCst);
        fixture.server.block.store(true, SeqCst);
        let mut lease = std::pin::pin!(fixture.owner.lease_for(&key, AccessRequest::Usable));
        assert!(poll_once(lease.as_mut()).is_pending());
        match unreadable {
            Some(error) => {
                fixture.store.0.fail_read.store(true, SeqCst);
                *fixture.store.0.fails_with.lock().expect("fake store") = Some(error);
            }
            None => fixture.store.0.hold_read.store(true, SeqCst),
        }
        fixture.server.block.store(false, SeqCst);
        let mut refused = poll_once(lease.as_mut());
        if unreadable.is_none() {
            assert!(refused.is_pending());
            fixture.advance(2);
            refused = poll_once(lease.as_mut());
        }

        assert_eq!(
            refused,
            Poll::Ready(Err(LeaseUnavailable::Ended {
                why: EnrollmentEnd::RefreshRefused
            }))
        );
        expected.push(line("machine_retire_enrollment", "grant_refused"));
        expected.push(line("machine_reconcile_rotation", logged));
    }
    assert_eq!(log.steps(), expected);
    assert_no_secret_logged(&log);
}

#[test]
fn a_removal_that_fails_is_logged_even_when_the_enrollment_is_then_marked_unusable() {
    let log = CapturedLog::install_for_process();
    let fixture = Fixture::new();
    fixture.store.0.fail_remove.store(true, SeqCst);
    let key = binding(1, 0).key();
    let ending = poll_once(std::pin::pin!(
        fixture.owner.end_enrollment(&key, EnrollmentEnd::Revoked)
    ));

    assert_eq!(ending, Poll::Ready(Ok(ConditionalWrite::Applied)));
    assert_eq!(
        log.steps(),
        [line("machine_retire_enrollment", "storage_error")]
    );

    // The store marks it too but does not say so in time. Reading it back shows the mark.
    let fixture = Fixture::new();
    fixture.store.0.fail_remove.store(true, SeqCst);
    fixture.store.0.hold_marker_ack.store(true, SeqCst);
    let mut ending = std::pin::pin!(fixture.owner.end_enrollment(&key, EnrollmentEnd::Revoked));
    assert!(poll_once(ending.as_mut()).is_pending());
    fixture.advance(1);

    assert_eq!(
        poll_once(ending.as_mut()),
        Poll::Ready(Ok(ConditionalWrite::Applied))
    );
    assert_eq!(
        log.steps(),
        vec![line("machine_retire_enrollment", "storage_error"); 3]
    );
    assert_no_secret_logged(&log);
}

/// The store does not say in time whether it removed the enrollment, so the owner reads the
/// store to find out.
#[test]
fn a_removal_whose_result_is_unknown_logs_why_it_could_not_be_checked() {
    let log = CapturedLog::install_for_process();
    let mut expected = Vec::new();
    let key = binding(1, 0).key();
    for (unreadable, told, logged) in [
        (Some(READ), Err(READ), "read_error"),
        (Some(DECODE), Err(DECODE), "decode_error"),
        (
            None,
            Err(CredentialStoreError::CleanupTimedOut),
            "storage_error",
        ),
    ] {
        let fixture = Fixture::new();
        fixture.store.0.hold_remove.store(true, SeqCst);
        let mut ending = std::pin::pin!(fixture.owner.end_enrollment(&key, EnrollmentEnd::Revoked));
        assert!(poll_once(ending.as_mut()).is_pending());
        match unreadable {
            Some(error) => {
                fixture.store.0.fail_read.store(true, SeqCst);
                *fixture.store.0.fails_with.lock().expect("fake store") = Some(error);
            }
            None => fixture.store.0.hold_read.store(true, SeqCst),
        }
        fixture.advance(1);
        let mut answered = poll_once(ending.as_mut());
        if unreadable.is_none() {
            assert!(answered.is_pending());
            fixture.advance(1);
            answered = poll_once(ending.as_mut());
        }

        assert_eq!(answered, Poll::Ready(told));
        expected.push(line("machine_retire_enrollment", "storage_error"));
        expected.push(line("machine_retire_enrollment", logged));
    }
    assert_eq!(log.steps(), expected);
    assert_no_secret_logged(&log);
}
