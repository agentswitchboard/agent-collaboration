use super::NativeTurnStatus as Status;
use super::{
    HeldBindingDisposition as Held, NativeEntryMode as Entry, NativeObservationEvent as Event,
    NativeReadObservation as Read, NativeResumeObservation as Resume,
    NativeRunFailureKind as Failure, NativeScheduleRunMachine as Run,
    NativeStartRefusal::{SessionBusy, SessionGone},
    NativeStartTurnObservation as Start, ObservationDecision as Decision,
    StartTurnDecision as Outcome,
};
use central_engine_test_support::reach::ReachTracker;
use hegel::generators as gs;

fn submitted(entry: Entry, read: Read) -> Run {
    let mut run = Run::new(entry);
    if entry == Entry::PersistedOrLive {
        run.on_read_thread(read).unwrap();
        run.on_resume_thread(Resume::IdleNoInProgressTurn).unwrap();
    }
    assert!(!run.submission_started());
    assert!(run.on_begin_submission());
    assert!(run.submission_started());
    run
}

fn callback(key: &str, matched_turn: bool) -> Event {
    Event::ServerCallback {
        request_key: key.into(),
        matched_turn,
    }
}

#[test]
fn resolving_one_of_two_requests_preserves_the_other_interrupt_policy() {
    let mut run = submitted(Entry::PersistedOrLive, Read::Idle);
    assert_eq!(
        run.on_start_turn(Start::Accepted),
        Some(Outcome::TurnAccepted)
    );
    for (key, matched) in [("0", true), ("\"0\"", false)] {
        assert_eq!(
            run.observe(callback(key, matched)),
            Decision::StartApprovalGrace(key.into())
        );
    }
    assert_eq!(
        run.observe(Event::ServerRequestResolved("0".into())),
        Decision::ClearApprovalGrace("0".into())
    );
    assert_eq!(
        run.observe(Event::ApprovalGraceElapsed("0".into())),
        Decision::Ignore
    );
    assert_eq!(
        run.observe(Event::ApprovalGraceElapsed("\"0\"".into())),
        Decision::RefuseCallbackAndFail {
            request_key: "\"0\"".into(),
            interrupt_turn: false,
            kind: Failure::ApprovalUnanswered,
        }
    );
}

#[test]
fn a_run_ends_once_and_never_reopens_submission() {
    let mut reach = ReachTracker::new(&[
        "held",
        "persisted",
        "idle",
        "not loaded",
        "missing",
        "active",
        "rejected read",
        "other",
        "invalid",
        "offline",
        "resumed",
        "busy resume",
        "bad resume",
        "offline resume",
        "unloaded resume",
        "rejected resume",
        "accepted",
        "missing turn",
        "unknown",
        "invalid input",
        "unavailable",
        "held unavailable finish",
        "rejected busy restore",
        "rejected transport finish",
        "rejected gone",
        "restore",
        "immediate",
        "grace",
        "resolved",
        "stale",
        "expired",
        "completed",
        "other terminal",
        "interrupted",
        "failed",
        "protocol",
        "disconnect",
    ]);
    hegel::Hegel::new(|case| {
        let reads = [
            (Read::Idle, Ok(()), "idle"),
            (Read::NotLoaded, Ok(()), "not loaded"),
            (Read::MissingNotLoaded, Ok(()), "missing"),
            (Read::Active, Err(SessionBusy), "active"),
            (Read::Rejected, Err(SessionGone), "rejected read"),
            (Read::Other, Err(SessionBusy), "other"),
            (Read::InvalidResponse, Err(SessionBusy), "invalid"),
            (Read::TransportUnavailable, Err(SessionBusy), "offline"),
        ];
        let resumes = [
            (Resume::IdleNoInProgressTurn, Ok(()), "resumed"),
            (
                Resume::ActiveOrInProgressTurn,
                Err(SessionBusy),
                "busy resume",
            ),
            (Resume::OtherOrInvalid, Err(SessionBusy), "bad resume"),
            (
                Resume::TransportUnavailable,
                Err(SessionBusy),
                "offline resume",
            ),
            (Resume::NotLoaded, Err(SessionGone), "unloaded resume"),
            (Resume::Rejected, Err(SessionGone), "rejected resume"),
        ];
        let (read, expected, label) =
            reads[usize::from(case.draw(gs::integers::<u8>().max_value(7)))];
        let mut run = Run::new(Entry::PersistedOrLive);
        assert!(!run.on_begin_submission());
        assert_eq!(run.on_read_thread(read), expected);
        assert!(!run.submission_started());
        reach.mark(label);
        if expected.is_ok() {
            let (resume, result, label) =
                resumes[usize::from(case.draw(gs::integers::<u8>().max_value(5)))];
            assert_eq!(run.on_resume_thread(resume), result);
            assert_eq!(run.on_begin_submission(), result.is_ok());
            assert_eq!(run.submission_started(), result.is_ok());
            reach.mark(label);
        } else {
            assert!(!run.on_begin_submission());
        }

        // Draw the submission independently so early refusals cannot starve later states.
        let follow = reads[usize::from(case.draw(gs::integers::<u8>().max_value(7)))].0;
        let rejected = Start::Rejected {
            follow_up_read: Some(follow),
        };
        let start = [
            Start::Accepted,
            Start::AcceptedMissingTurnId,
            Start::AmbiguousOrTimeout,
            Start::InvalidInput,
            Start::Unavailable,
            rejected,
        ][usize::from(case.draw(gs::integers::<u8>().max_value(5)))];
        let key = case.draw(gs::integers::<u16>()).to_string();
        let matched = case.draw(gs::booleans());
        let resolved = case.draw(gs::booleans());
        let end = case.draw(gs::integers::<u8>().max_value(5));
        for (entry, initial) in [
            (Entry::HeldUnmaterialized, Read::Idle),
            (Entry::PersistedOrLive, Read::Idle),
            (Entry::PersistedOrLive, Read::NotLoaded),
            (Entry::PersistedOrLive, Read::MissingNotLoaded),
        ] {
            let held = entry == Entry::HeldUnmaterialized;
            let mut run = submitted(entry, initial);
            reach.mark(if held { "held" } else { "persisted" });
            let unsent = |reason, disposition| Outcome::DefinitivelyUnsent {
                reason,
                held: if held { disposition } else { Held::None },
            };
            let (outcome, label) = match start {
                Start::Accepted => (Outcome::TurnAccepted, "accepted"),
                Start::AcceptedMissingTurnId => (Outcome::AmbiguousAfterDispatch, "missing turn"),
                Start::AmbiguousOrTimeout => (Outcome::AmbiguousAfterDispatch, "unknown"),
                Start::InvalidInput => (unsent(SessionBusy, Held::Restore), "invalid input"),
                Start::Unavailable => (unsent(SessionBusy, Held::Finish), "unavailable"),
                Start::Rejected { .. } => match follow {
                    Read::NotLoaded | Read::MissingNotLoaded | Read::Rejected => {
                        (unsent(SessionGone, Held::Restore), "rejected gone")
                    }
                    Read::TransportUnavailable => (
                        unsent(SessionBusy, Held::Finish),
                        "rejected transport finish",
                    ),
                    _ => (unsent(SessionBusy, Held::Restore), "rejected busy restore"),
                },
            };
            assert_eq!(run.on_start_turn(start), Some(outcome));
            assert!(run.submission_started());
            // Only a held binding can actually be restored or finished.
            if held || !matches!(start, Start::Rejected { .. }) {
                reach.mark(label);
            }
            if held && start == Start::Unavailable {
                reach.mark("held unavailable finish");
            }
            if matches!(
                outcome,
                Outcome::DefinitivelyUnsent {
                    held: Held::Restore,
                    ..
                }
            ) {
                reach.mark("restore");
            }
            assert_eq!(run.on_start_turn(Start::Accepted), None);
            assert_eq!(run.observe(Event::Unrelated), Decision::Ignore);
            if start == Start::Accepted {
                let action = run.observe(callback(&key, matched));
                if held || initial != Read::Idle {
                    assert_eq!(
                        action,
                        Decision::RefuseCallbackAndFail {
                            request_key: key.clone(),
                            interrupt_turn: matched,
                            kind: Failure::ApprovalUnavailable,
                        }
                    );
                    reach.mark("immediate");
                } else {
                    assert_eq!(action, Decision::StartApprovalGrace(key.clone()));
                    reach.mark("grace");
                    assert_eq!(
                        run.observe(Event::ServerRequestResolved(format!("other-{key}"))),
                        Decision::Ignore
                    );
                    if resolved {
                        assert_eq!(
                            run.observe(Event::ServerRequestResolved(key.clone())),
                            Decision::ClearApprovalGrace(key.clone())
                        );
                        reach.mark("resolved");
                        assert_eq!(
                            run.observe(Event::ApprovalGraceElapsed(key.clone())),
                            Decision::Ignore
                        );
                        reach.mark("stale");
                        let (event, decision, label) = match end {
                            0 => (
                                Event::TurnCompleted(Status::Completed),
                                Decision::Finish,
                                "completed",
                            ),
                            1 => (
                                Event::TurnCompleted(Status::Interrupted),
                                Decision::Fail(Failure::TurnStopped),
                                "interrupted",
                            ),
                            2 => (
                                Event::TurnCompleted(Status::Failed),
                                Decision::Fail(Failure::TurnStopped),
                                "failed",
                            ),
                            4 => (
                                Event::TurnCompleted(Status::Other),
                                Decision::Fail(Failure::TurnStopped),
                                "other terminal",
                            ),
                            3 => (
                                Event::InvalidServerMessage,
                                Decision::Fail(Failure::ProtocolViolation),
                                "protocol",
                            ),
                            _ => (
                                Event::ConnectionLostOrRetired,
                                Decision::Fail(Failure::SessionEnded),
                                "disconnect",
                            ),
                        };
                        assert_eq!(run.observe(event), decision);
                        reach.mark(label);
                    } else {
                        assert_eq!(
                            run.observe(Event::ApprovalGraceElapsed(key.clone())),
                            Decision::RefuseCallbackAndFail {
                                request_key: key.clone(),
                                interrupt_turn: matched,
                                kind: Failure::ApprovalUnanswered,
                            }
                        );
                        reach.mark("expired");
                    }
                }
            }
            for late in [
                callback(&key, matched),
                Event::TurnCompleted(Status::Completed),
                Event::ConnectionLostOrRetired,
            ] {
                assert_eq!(run.observe(late), Decision::Ignore);
                assert!(!run.on_begin_submission());
                assert_eq!(run.on_start_turn(Start::Unavailable), None);
                assert!(run.submission_started());
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(1024).seed(Some(16701)))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}
