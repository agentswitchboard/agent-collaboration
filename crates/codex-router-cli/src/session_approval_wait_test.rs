//! The owner's Switchboard link names exactly one approval, and a wait reads
//! the approval only within one absolute deadline on its injected clock:
//! however long each read or pause takes, no read starts after it, and a
//! still pending approval is refused there.
use router_clock::ClockNow as _;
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
        if reads == 1 {
            clock
                .advance(APPROVAL_WAIT_LIMIT - remaining - APPROVAL_POLL_INTERVAL)
                .unwrap();
            return Ok(pending());
        }
        Err(SessionCommandError::Operator(OperatorClientError::HostNotRunning).into())
    });
    {
        tokio::pin!(waiting);
        assert!(futures_util::poll!(waiting.as_mut()).is_pending());
        clock.advance(APPROVAL_POLL_INTERVAL).unwrap();
        assert!(futures_util::poll!(waiting.as_mut()).is_pending());
        clock.advance(remaining).unwrap();
        assert!(matches!(
            futures_util::poll!(waiting.as_mut()),
            std::task::Poll::Ready(Err(SessionCommandError::StillPending { approval_id, last_failure: Some(cause) })) if approval_id == APPROVAL && matches!(*cause, SessionCommandError::Operator(OperatorClientError::HostNotRunning))
        ));
    }
    assert_eq!(reads, 2);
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
                matches!(waited, Err(SessionCommandError::StillPending { approval_id: ref id, last_failure: None }) if id == APPROVAL),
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
    assert!(
        matches!(waited, Err(SessionCommandError::StillPending { approval_id: ref id, last_failure: None }) if id == APPROVAL)
    );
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
    assert!(
        matches!(waited, Err(SessionCommandError::StillPending { approval_id: ref id, last_failure: None }) if id == APPROVAL)
    );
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
    assert!(
        matches!(waited, Err(SessionCommandError::StillPending { approval_id: ref id, last_failure: None }) if id == APPROVAL)
    );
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

#[tokio::test]
async fn corrupt_enrollment_store_returns_enrollment_read_not_missing_origin() {
    let root = operator_socket_root();
    std::fs::write(
        root.path().join("credentials.sqlite"),
        b"invalid sqlite database",
    )
    .unwrap();
    assert!(
        matches!(resolve_approval_origin(root.path()).await, Err(SessionCommandError::EnrollmentRead(message)) if !message.is_empty())
    );
}

#[tokio::test]
async fn host_not_running_within_transient_budget_recovers_when_host_returns() {
    let clock = manual_clock();
    let mut reads = 0;
    let result = with_clock_driven(
        &clock,
        wait_for_owner(&clock, APPROVAL, async |_| {
            reads += 1;
            if reads <= 4 {
                return Err(
                    SessionCommandError::Operator(OperatorClientError::HostNotRunning).into(),
                );
            }
            Ok(approval(
                SessionApprovalAction::SessionAdmission,
                SessionApprovalStanding::Approved,
            ))
        }),
    )
    .await;
    assert_eq!(result.unwrap().standing, SessionApprovalStanding::Approved);
    assert_eq!(reads, 5);
}

async fn sustained_failure(
    make_error: fn() -> SessionCommandError,
    slow: bool,
) -> SessionCommandError {
    let clock = manual_clock();
    let started = clock.monotonic_now();
    let mut budgets = Vec::new();
    let error = {
        let waiting = wait_for_owner(&clock, APPROVAL, async |budget| {
            budgets.push(budget);
            if slow {
                clock.sleep_for(CHECK_REQUEST_DEADLINE).await;
            }
            Err(make_error().into())
        });
        tokio::pin!(waiting);
        for _ in 0..60 {
            tokio::task::yield_now().await;
            assert!(futures_util::poll!(waiting.as_mut()).is_pending());
            clock.advance(Duration::from_secs(1)).unwrap();
        }
        let std::task::Poll::Ready(Err(error)) = futures_util::poll!(waiting.as_mut()) else {
            panic!("outage did not stop at 60 seconds");
        };
        error
    };
    assert_eq!(
        clock.monotonic_now(),
        started.after(super::CONSECUTIVE_TRANSIENT_FAILURE_LIMIT)
    );
    if slow {
        assert_eq!(budgets, [CHECK_REQUEST_DEADLINE, Duration::from_secs(27)]);
    } else {
        assert_eq!(budgets.len(), 20);
    }
    assert!(error.to_string().contains(&make_error().to_string()));
    let SessionCommandError::StillPending {
        approval_id,
        last_failure: Some(cause),
    } = error
    else {
        panic!("lost outage cause");
    };
    assert_eq!(approval_id, APPROVAL);
    *cause
}

#[tokio::test]
async fn host_not_running_sustained_past_transient_budget_stops_at_budget_with_cause() {
    assert!(matches!(
        sustained_failure(|| OperatorClientError::HostNotRunning.into(), false).await,
        SessionCommandError::Operator(OperatorClientError::HostNotRunning)
    ));
}

#[tokio::test]
async fn fast_central_refusals_and_slow_timeouts_stop_at_the_same_elapsed_budget() {
    use codex_router_host::WorkspaceSelectionError::CentralLinkUnavailable;
    assert!(matches!(
        sustained_failure(|| CentralLinkUnavailable.into(), false).await,
        SessionCommandError::Selection(CentralLinkUnavailable)
    ));
    assert!(matches!(
        sustained_failure(|| OperatorClientError::Timeout.into(), true).await,
        SessionCommandError::Operator(OperatorClientError::Timeout)
    ));
}

#[tokio::test]
async fn pending_reply_after_transient_streak_resets_budget_and_clears_last_failure() {
    let clock = manual_clock();
    let deadline = clock.monotonic_now().after(APPROVAL_WAIT_LIMIT);
    let mut reads = 0;
    let result = drive_wait(
        &clock,
        wait_for_owner(&clock, APPROVAL, async |_| {
            reads += 1;
            if matches!(reads, 1..=19 | 21..=39) {
                return Err(SessionCommandError::Operator(OperatorClientError::Timeout).into());
            }
            Ok(pending())
        }),
    )
    .await;
    assert!(matches!(
        result,
        Err(SessionCommandError::StillPending {
            last_failure: None,
            ..
        })
    ));
    assert_eq!(clock.monotonic_now(), deadline);
}

#[test]
fn hegel_approval_histories_obey_both_cutoffs_and_stop_on_a_terminal_reply() {
    use hegel::generators as gs;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut reach = [0; 4];
    hegel::Hegel::new(|case: hegel::TestCase| {
        let steps: Vec<_> = (0..case.draw(gs::integers::<usize>().max_value(40))).map(|_| (
            case.draw(gs::integers::<u8>().max_value(3)),
            case.draw(gs::integers::<u64>().max_value(30)),
        )).collect();
        let tail = case.draw(gs::booleans());
        runtime.block_on(async {
            let clock = manual_clock();
            let start = clock.monotonic_now();
            let mut history = steps.into_iter();
            let mut outage = None;
            let mut terminal = None;
            let result = {
                let waiting = wait_for_owner(&clock, APPROVAL, async |budget| {
                    assert!(terminal.is_none());
                    let at = clock.monotonic_now().saturating_duration_since(start).as_secs();
                    assert!(at < 960);
                    if let Some(first) = outage {
                        assert!(at < first + 60);
                        assert!(budget.as_secs() <= first + 60 - at);
                    }
                    let (kind, seconds) = history.next().unwrap_or((u8::from(tail), 0));
                    clock.sleep_for(Duration::from_secs(seconds)).await;
                    match kind {
                        0 => { outage = None; Ok(pending()) }
                        1 => {
                            outage.get_or_insert(at);
                            Err(SessionCommandError::Operator(OperatorClientError::Timeout).into())
                        }
                        2 => {
                            terminal = Some((kind, clock.monotonic_now()));
                            Err(SessionCommandError::MissingSessionApproval.into())
                        }
                        _ => {
                            terminal = Some((kind, clock.monotonic_now()));
                            Ok(approval(SessionApprovalAction::SessionAdmission, SessionApprovalStanding::Approved))
                        }
                    }
                });
                drive_wait(&clock, waiting).await
            };
            let elapsed = clock.monotonic_now().saturating_duration_since(start).as_secs();
            if let Some((kind, at)) = terminal {
                assert_eq!(clock.monotonic_now(), at);
                if kind == 2 {
                    assert!(matches!(result, Err(SessionCommandError::MissingSessionApproval)));
                    reach[2] += 1;
                } else {
                    assert_eq!(result.unwrap().standing, SessionApprovalStanding::Approved);
                    reach[3] += 1;
                }
            } else {
                assert_eq!(elapsed, outage.map_or(960, |first| 960.min(first + 60)));
                assert!(matches!(result, Err(SessionCommandError::StillPending {last_failure, ..}) if last_failure.is_some() == outage.is_some()));
                reach[usize::from(outage.is_some())] += 1;
            }
        });
    }).settings(hegel::Settings::new().test_cases(256).seed(Some(0x604))).run();
    println!("approval histories [pending, outage, permanent, approved]: {reach:?}");
    assert!(reach.into_iter().all(|count| count > 0));
}

// Advance only after the wait has registered its next sleep. Yield between polls
// so the runtime's cooperative task budget cannot consume simulated time.
async fn drive_wait<T>(clock: &router_clock::ManualClock, waiting: impl Future<Output = T>) -> T {
    let deadline = clock.monotonic_now().after(APPROVAL_WAIT_LIMIT);
    tokio::pin!(waiting);
    loop {
        tokio::task::yield_now().await;
        if let std::task::Poll::Ready(result) = futures_util::poll!(waiting.as_mut()) {
            return result;
        }
        let now = clock.monotonic_now();
        let next = clock
            .active_waits()
            .iter()
            .map(|wait| wait.deadline)
            .min()
            .unwrap();
        assert!(next > now && next <= deadline);
        clock.advance(next.saturating_duration_since(now)).unwrap();
    }
}
