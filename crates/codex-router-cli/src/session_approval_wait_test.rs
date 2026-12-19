//! The owner's Switchboard link names exactly one approval, and a wait reads
//! the approval only within one absolute deadline on its injected clock:
//! however long each read or pause takes, no read starts after it, and a
//! still pending approval is refused there.
use std::time::Duration;

use codex_router_host::{
    HostCoordinationPaths, OperatorRequest, SessionApprovalAction, SessionApprovalStanding,
    decode_operator_request,
};
use router_clock::RuntimeClock as _;
use switchboard_credentials_store::CredentialsStore;
use switchboard_machine_enrollment::{
    BindingGeneration, ConditionalWrite, CredentialStore as _, EnrollmentEnd, EnrollmentMetadata,
};
use switchboard_machine_enrollment_store::{
    MachineEnrollmentStatus, read_machine_enrollment_status_in_directory,
};
use tokio::{io::AsyncReadExt as _, net::UnixListener};

use super::{
    APPROVAL_POLL_INTERVAL, APPROVAL_WAIT_LIMIT, ApprovalPollError, CHECK_REQUEST_DEADLINE,
    approval_link, resolve_approval_origin, session_approval_over_socket, wait_for_owner,
};
use crate::host_command::operator_client::OperatorClientError;
use crate::session_command_contract::SessionCommandError;
use crate::session_test_host::{
    APPROVAL, APPROVAL_URL, approval, enrolled_operator_socket_root, manual_clock,
    operator_socket_root, with_clock_driven, write_approval_enrollment,
};

fn pending() -> codex_router_host::SessionApprovalSummary {
    approval(
        SessionApprovalAction::SessionAdmission,
        SessionApprovalStanding::Pending,
    )
}

#[tokio::test]
async fn the_approval_link_uses_the_enrolled_sign_in_origin_without_a_double_slash() {
    let root = enrolled_operator_socket_root().await;
    let origin = resolve_approval_origin(root.path()).await.unwrap();

    assert_eq!(origin, "https://sign-in.example");
    assert_eq!(approval_link(&origin, APPROVAL).unwrap(), APPROVAL_URL);
    assert_eq!(
        approval_link("https://sign-in.example/", APPROVAL).unwrap(),
        APPROVAL_URL
    );
}

#[test]
fn the_approval_link_refuses_malformed_and_non_origin_urls() {
    for origin in [
        "not a URL",
        "http://sign-in.example/",
        "https://user@sign-in.example/",
        "https://sign-in.example/account",
        "https://sign-in.example/?account=other",
        "https://sign-in.example/#approval",
    ] {
        assert!(
            matches!(
                approval_link(origin, APPROVAL),
                Err(SessionCommandError::MissingApprovalOrigin)
            ),
            "{origin}"
        );
    }
}

#[tokio::test]
async fn an_approval_origin_requires_active_enrollment_metadata() {
    let root = operator_socket_root();
    assert!(matches!(
        read_machine_enrollment_status_in_directory(root.path())
            .await
            .unwrap(),
        MachineEnrollmentStatus::DatabaseAbsent
    ));
    assert!(matches!(
        resolve_approval_origin(root.path()).await,
        Err(SessionCommandError::MissingApprovalOrigin)
    ));

    CredentialsStore::open_in_directory_with_clock(root.path(), &manual_clock())
        .await
        .unwrap()
        .close()
        .await
        .unwrap();
    assert!(matches!(
        read_machine_enrollment_status_in_directory(root.path())
            .await
            .unwrap(),
        MachineEnrollmentStatus::MachineAbsent
    ));
    assert!(matches!(
        resolve_approval_origin(root.path()).await,
        Err(SessionCommandError::MissingApprovalOrigin)
    ));

    let store = write_approval_enrollment(root.path()).await;
    assert_eq!(
        store
            .remove(
                BindingGeneration::from_persisted(1).unwrap(),
                EnrollmentEnd::Revoked
            )
            .await
            .unwrap(),
        ConditionalWrite::Applied
    );
    store.close().await.unwrap();
    assert!(matches!(
        read_machine_enrollment_status_in_directory(root.path())
            .await
            .unwrap(),
        MachineEnrollmentStatus::Present {
            metadata: EnrollmentMetadata::Ended { .. },
            ..
        }
    ));
    assert!(matches!(
        resolve_approval_origin(root.path()).await,
        Err(SessionCommandError::MissingApprovalOrigin)
    ));
}

#[tokio::test]
async fn a_socket_timeout_retries_at_the_next_poll_interval() {
    let clock = manual_clock();
    let started = clock.monotonic_now();
    let mut read_starts = Vec::new();
    let waited = {
        let waiting = wait_for_owner(&clock, APPROVAL, async |_budget| {
            read_starts.push(clock.monotonic_now());
            if read_starts.len() == 1 {
                return Err(ApprovalPollError::from(SessionCommandError::Operator(
                    OperatorClientError::Timeout,
                )));
            }
            Ok(approval(
                SessionApprovalAction::SessionAdmission,
                SessionApprovalStanding::Approved,
            ))
        });
        tokio::pin!(waiting);
        assert!(futures_util::poll!(waiting.as_mut()).is_pending());
        let tick = Duration::from_millis(1);
        clock.advance(APPROVAL_POLL_INTERVAL - tick).unwrap();
        assert!(futures_util::poll!(waiting.as_mut()).is_pending());
        clock.advance(tick).unwrap();
        futures_util::poll!(waiting.as_mut())
    };

    assert!(matches!(waited, std::task::Poll::Ready(Ok(reply))
        if reply.standing == SessionApprovalStanding::Approved));
    assert_eq!(
        read_starts,
        [started, started.after(APPROVAL_POLL_INTERVAL)]
    );
}

#[tokio::test]
async fn a_transient_failure_near_the_deadline_only_waits_the_time_left() {
    let clock = manual_clock();
    let remaining = Duration::from_secs(1);
    let mut reads = 0;
    let waiting = wait_for_owner(&clock, APPROVAL, async |_budget| {
        reads += 1;
        clock.advance(APPROVAL_WAIT_LIMIT - remaining).unwrap();
        Err(SessionCommandError::Operator(OperatorClientError::HostNotRunning).into())
    });
    {
        tokio::pin!(waiting);
        assert!(futures_util::poll!(waiting.as_mut()).is_pending());
        clock.advance(remaining).unwrap();
        assert!(matches!(
            futures_util::poll!(waiting.as_mut()),
            std::task::Poll::Ready(Err(SessionCommandError::StillPending(id))) if id == APPROVAL
        ));
    }
    assert_eq!(reads, 1);
}

#[tokio::test]
async fn a_socket_that_holds_its_reply_times_out_on_the_injected_clock() {
    let root = operator_socket_root();
    let paths = HostCoordinationPaths::for_router_root(root.path());
    let listener = UnixListener::bind(paths.operator_socket()).unwrap();
    let clock = manual_clock();
    let request = OperatorRequest::CheckSessionApproval {
        approval_id: APPROVAL.to_owned(),
    };
    let reading = session_approval_over_socket(
        paths.operator_socket(),
        request.clone(),
        &clock,
        CHECK_REQUEST_DEADLINE,
    );
    tokio::pin!(reading);
    let (mut stream, _) = tokio::select! {
        result = &mut reading => panic!("approval read finished before connecting: {result:?}"),
        accepted = listener.accept() => accepted.unwrap(),
    };
    let mut bytes = Vec::new();
    tokio::select! {
        result = &mut reading => panic!("approval read finished before the Host read it: {result:?}"),
        received = stream.read_to_end(&mut bytes) => { received.unwrap(); },
    }
    assert_eq!(decode_operator_request(&bytes).unwrap(), request);

    let one_second = Duration::from_secs(1);
    clock.advance(CHECK_REQUEST_DEADLINE - one_second).unwrap();
    assert!(futures_util::poll!(reading.as_mut()).is_pending());
    clock.advance(one_second).unwrap();
    assert!(matches!(
        futures_util::poll!(reading.as_mut()),
        std::task::Poll::Ready(Err(SessionCommandError::Operator(
            OperatorClientError::Timeout
        )))
    ));
}

/// A read that returns `approved` only once the 16-minute cutoff has passed
/// (or exactly at it) is not acted on: the wait already ended still pending.
/// The same reply a second before the cutoff is accepted.
#[tokio::test]
async fn a_settled_reply_arriving_at_or_after_the_cutoff_is_not_accepted() {
    let one_second = Duration::from_secs(1);
    for (read_takes, accepted) in [
        (APPROVAL_WAIT_LIMIT + one_second, false),
        (APPROVAL_WAIT_LIMIT, false),
        (APPROVAL_WAIT_LIMIT - one_second, true),
    ] {
        let clock = manual_clock();
        let waited = wait_for_owner(&clock, APPROVAL, async |_budget| {
            clock.advance(read_takes).unwrap();
            Ok(approval(
                SessionApprovalAction::SessionAdmission,
                SessionApprovalStanding::Approved,
            ))
        })
        .await;
        if accepted {
            assert_eq!(
                waited.unwrap().standing,
                SessionApprovalStanding::Approved,
                "{read_takes:?}"
            );
        } else {
            assert!(
                matches!(waited, Err(SessionCommandError::StillPending(ref id)) if id == APPROVAL),
                "{read_takes:?}: {waited:?}"
            );
        }
    }
}

/// A read that never answers is cut off by the deadline on the injected
/// clock itself: it is still in flight just before 16 minutes, and the wait
/// ends still pending as soon as the clock reaches them.
#[tokio::test]
async fn a_read_that_never_answers_is_cut_off_at_the_deadline() {
    let clock = manual_clock();
    let waiting = wait_for_owner(&clock, APPROVAL, async |_budget| {
        std::future::pending::<Result<codex_router_host::SessionApprovalSummary, _>>().await
    });
    tokio::pin!(waiting);
    // Start the wait: it sets its deadline and its read is now in flight.
    assert!(futures_util::poll!(waiting.as_mut()).is_pending());
    // One second short of the deadline the read is still in flight.
    clock
        .advance(APPROVAL_WAIT_LIMIT - Duration::from_secs(1))
        .unwrap();
    assert!(
        futures_util::poll!(waiting.as_mut()).is_pending(),
        "the wait ended before its deadline"
    );
    // Reaching the deadline ends it at once, still pending.
    clock.advance(Duration::from_secs(1)).unwrap();
    let waited = waiting.await;
    assert!(matches!(waited, Err(SessionCommandError::StillPending(ref id)) if id == APPROVAL));
}

#[tokio::test]
async fn a_pending_wait_reads_until_its_absolute_deadline_and_no_longer() {
    let clock = manual_clock();
    let started = clock.monotonic_now();
    let deadline = started.after(APPROVAL_WAIT_LIMIT);
    let mut read_starts = Vec::new();
    let waited = with_clock_driven(
        &clock,
        wait_for_owner(&clock, APPROVAL, async |budget| {
            read_starts.push((clock.monotonic_now(), budget));
            Ok(pending())
        }),
    )
    .await;
    assert!(matches!(waited, Err(SessionCommandError::StillPending(id)) if id == APPROVAL));
    // It never stopped early, and no read started at or past the deadline.
    assert!(clock.monotonic_now() >= deadline);
    assert!(!read_starts.is_empty());
    for (at, budget) in &read_starts {
        assert!(*at < deadline, "a read started past the deadline");
        assert!(*budget <= CHECK_REQUEST_DEADLINE);
        assert!(*budget <= deadline.saturating_duration_since(*at));
    }
}

/// Reads that each take five minutes on the injected clock: the wait stops at
/// the 16-minute deadline after four reads, not after hundreds of polls, and
/// the last read is only given the time left.
#[tokio::test]
async fn slow_reads_end_the_wait_at_the_deadline_not_after_a_read_count() {
    const SLOW_READ: Duration = Duration::from_secs(5 * 60);
    let clock = manual_clock();
    let started = clock.monotonic_now();
    let deadline = started.after(APPROVAL_WAIT_LIMIT);
    let mut read_starts = Vec::new();
    let waited = with_clock_driven(
        &clock,
        wait_for_owner(&clock, APPROVAL, async |budget| {
            read_starts.push((clock.monotonic_now(), budget));
            clock.advance(SLOW_READ).unwrap();
            Ok(pending())
        }),
    )
    .await;
    assert!(matches!(waited, Err(SessionCommandError::StillPending(id)) if id == APPROVAL));
    assert_eq!(read_starts.len(), 4, "{read_starts:?}");
    for (at, budget) in &read_starts {
        assert!(*at < deadline, "a read started past the deadline");
        assert!(*budget <= deadline.saturating_duration_since(*at));
    }
    // The fourth read starts with under a minute left and is given no more.
    let (last_at, last_budget) = read_starts[3];
    assert!(deadline.saturating_duration_since(last_at) < Duration::from_secs(60));
    assert!(last_budget <= CHECK_REQUEST_DEADLINE);
}
