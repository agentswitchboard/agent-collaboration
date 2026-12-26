use crate::{relay_test_fixture::*, *};
use futures_util::StreamExt as _;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use router_clock::RuntimeClock as _;
use serde_json::json;
use std::{collections::BTreeMap, time::Duration};
use switchboard_message_system::machine_token_port::MachineTokenRefusal;

fn seconds(count: u64) -> Duration {
    Duration::from_secs(count)
}

#[tokio::test]
async fn a_list_is_answered_with_nobody_asked_and_later_with_the_portals_own() {
    let fixture = Fixture::new(1);
    let list = ProgramRequest::read(&json!({ "id": "a", "method": "tools/list" })).unwrap();

    let before = fixture.relay.list_tools(&list);
    settle().await;
    assert_eq!(before["id"], "a");
    assert_eq!(before["result"]["tools"][0]["name"], "search_tools");
    assert!(fixture.sign_in.asked.lock().unwrap().is_empty());
    assert!(fixture.portal.lists.lock().unwrap().is_empty());

    // The first token a call needs reads the Portal's list, once for all sessions.
    *fixture.portal.list.lock().unwrap() =
        answered(json!({ "tools": [{ "name": "new", "unknown": [1] }], "extra": 2 }));
    fixture.answer(1, 1).await;
    settle().await;
    fixture.answer(1, 2).await;
    settle().await;
    let after = fixture.relay.list_tools(&list);
    assert_eq!(
        after["result"],
        json!({ "tools": [{ "name": "new", "unknown": [1] }], "extra": 2 })
    );
    assert_eq!(fixture.portal.lists.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_answer_passes_unread_under_the_programs_own_id() {
    let fixture = Fixture::new(1);
    let result = json!({ "content": [{ "type": "new-kind" }], "surprise": { "a": null } });
    let error = PortalExchange::Answered(PortalAnswer(
        json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": -32602, "message": "Unknown or denied tool.", "x": 1 } })
            .as_object().unwrap().clone(),
    ));
    fixture.portal.next.lock().unwrap().extend([
        Next::Exchange(answered(result.clone())),
        Next::Exchange(error),
    ]);

    assert_eq!(
        fixture.answer(1, 41).await,
        json!({ "jsonrpc": "2.0", "id": 41, "result": result })
    );
    assert_eq!(
        fixture.answer(1, 42).await,
        json!({ "jsonrpc": "2.0", "id": 42, "error": { "code": -32602, "message": "Unknown or denied tool.", "x": 1 } })
    );
}

#[tokio::test]
async fn a_call_waits_an_hour_for_a_person_and_tells_its_progress_under_the_programs_token() {
    let fixture = Fixture::new(1);
    fixture
        .portal
        .next
        .lock()
        .unwrap()
        .push_back(Next::WaitForApproval);
    let mut messages = fixture.begin(1, 7);

    let mut seen = Vec::new();
    for _ in 0..60 {
        seen.push(fixture.drive(messages.next()).await.unwrap());
    }
    assert!(
        fixture
            .clock
            .monotonic_now()
            .saturating_duration_since(router_clock::ClockInstant::ZERO)
            >= seconds(3600)
    );
    fixture.portal.approved.send_replace(true);
    let answer = fixture.drive(messages.next()).await.unwrap();

    assert_eq!(
        seen[59]["params"],
        json!({ "progressToken": "progress-7", "progress": 60, "unknown": true })
    );
    assert_eq!(answer["result"]["approved"], true);
    assert_eq!(answer["id"], 7);
    assert!(messages.next().await.is_none());
}

#[tokio::test]
async fn a_program_that_gives_up_closes_the_request_at_the_portal() {
    let fixture = Fixture::new(1);
    fixture
        .portal
        .next
        .lock()
        .unwrap()
        .push_back(Next::WaitForApproval);
    let mut messages = fixture.begin(1, 7);
    fixture.drive(messages.next()).await.unwrap();
    assert_eq!(*fixture.portal.waiting.borrow(), 1);

    drop(messages);

    assert_eq!(*fixture.portal.waiting.borrow(), 0);
}

#[tokio::test]
async fn a_refused_caller_gets_one_new_token_and_the_call_runs_once() {
    let fixture = Fixture::new(1);
    fixture
        .portal
        .next
        .lock()
        .unwrap()
        .push_back(Next::Exchange(PortalExchange::CallerRefused));

    let answer = fixture.answer(1, 1).await;

    assert!(answer["result"]["isError"].is_null(), "{answer}");
    let sent = fixture.portal.sent.lock().unwrap();
    let tokens: Vec<_> = sent.iter().map(|call| call.token.as_str()).collect();
    assert_eq!(tokens, ["canary-1", "canary-2"]);
}

#[tokio::test]
async fn a_caller_refused_twice_reads_that_it_is_not_permitted() {
    let fixture = Fixture::new(1);
    let refused = Next::Exchange(PortalExchange::CallerRefused);
    fixture
        .portal
        .next
        .lock()
        .unwrap()
        .extend([refused.clone(), refused]);

    let answer = fixture.answer(1, 1).await;

    assert!(sentence(&answer).contains("tracker__add was not run: this session is not permitted"));
    assert_eq!(fixture.portal.sent.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_call_whose_answer_was_lost_is_not_sent_again() {
    let fixture = Fixture::new(1);
    fixture
        .portal
        .next
        .lock()
        .unwrap()
        .push_back(Next::Exchange(PortalExchange::AnswerLost));

    let answer = fixture.answer(1, 1).await;

    assert!(sentence(&answer).starts_with("It is not known whether tracker__add ran:"));
    assert_eq!(fixture.portal.sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_unreachable_portal_is_tried_five_times_more_and_then_named() {
    let fixture = Fixture::new(1);
    fixture
        .portal
        .next
        .lock()
        .unwrap()
        .extend(vec![Next::Exchange(PortalExchange::NotSent); 6]);

    let answer = fixture.answer(1, 1).await;

    assert!(sentence(&answer).contains("cannot be reached"), "{answer}");
    assert!(sentence(&answer).contains("Try again in 5 seconds"));
    assert_eq!(fixture.portal.sent.lock().unwrap().len(), 6);
    assert_eq!(fixture.sign_in.asked.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn sign_in_refusals_are_told_with_what_to_do_and_only_passing_ones_are_repeated() {
    let later = SignInRefusal::TryLater {
        retry_after: Some(seconds(7)),
    };
    for (answers, asked, told) in [
        (
            vec![SignInRefusal::EnrollmentRefused],
            1,
            "codex-router enroll",
        ),
        (
            vec![SignInRefusal::OrganizationRefused],
            1,
            "check this Mac's organization",
        ),
        (
            vec![SignInRefusal::RequestRefused { status: 400 }],
            1,
            "HTTP 400",
        ),
        (vec![SignInRefusal::UnreadableAnswer], 1, "cannot read"),
        (
            vec![SignInRefusal::MachineTokenInvalid; 2],
            2,
            "codex-router enroll",
        ),
        (vec![later; 6], 6, "Try again in 7 seconds"),
        (
            vec![SignInRefusal::TryLater {
                retry_after: Some(seconds(3600)),
            }],
            1,
            "Try again in 3600 seconds",
        ),
    ] {
        let fixture = Fixture::new(1);
        fixture.sign_in.next.lock().unwrap().extend(answers.clone());

        let answer = fixture.answer(1, 1).await;

        assert!(sentence(&answer).contains(told), "{answers:?}: {answer}");
        assert_eq!(
            fixture.sign_in.asked.lock().unwrap().len(),
            asked,
            "{answers:?}"
        );
        assert!(fixture.portal.sent.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn sign_in_comes_back_within_its_repeats_and_the_call_runs() {
    let fixture = Fixture::new(1);
    let later = SignInRefusal::TryLater {
        retry_after: Some(seconds(5)),
    };
    fixture.sign_in.next.lock().unwrap().extend(vec![later; 5]);

    let answer = fixture.answer(1, 1).await;

    assert!(answer["result"]["isError"].is_null(), "{answer}");
    let asked = fixture.sign_in.asked.lock().unwrap();
    for pair in asked.windows(2) {
        assert!(pair[1].at.saturating_duration_since(pair[0].at) >= seconds(5));
    }
}

#[tokio::test]
async fn a_refused_machine_token_is_renewed_once() {
    let fixture = Fixture::new(1);
    fixture
        .sign_in
        .next
        .lock()
        .unwrap()
        .push_back(SignInRefusal::MachineTokenInvalid);

    fixture.answer(1, 1).await;

    let asked = fixture.sign_in.asked.lock().unwrap();
    let used: Vec<_> = asked.iter().map(|ask| ask.machine_token.as_str()).collect();
    assert_eq!(used, ["machine-1", "machine-2"]);
}

#[tokio::test]
async fn a_machine_token_near_its_end_is_renewed_once_even_when_the_new_one_is_short_too() {
    let fixture = Fixture::new(3);
    *fixture.mac.lifetime.lock().unwrap() = seconds(240);
    fixture.mac.machine_token_ends_in(seconds(299));

    for session in 1..=3 {
        fixture.answer(session, 1).await;
    }

    assert_eq!(*fixture.mac.renewals.lock().unwrap(), [2]);
    let asked = fixture.sign_in.asked.lock().unwrap();
    assert!(asked.iter().all(|ask| ask.machine_token == "machine-2"));
}

#[tokio::test]
async fn a_token_is_used_until_thirty_seconds_before_its_end() {
    let fixture = Fixture::new(1);
    fixture.answer(1, 1).await;
    fixture.clock.advance(seconds(265)).unwrap();
    fixture.answer(1, 2).await;
    assert_eq!(fixture.sign_in.asked.lock().unwrap().len(), 1);

    fixture.clock.advance(seconds(6)).unwrap();
    fixture.answer(1, 3).await;
    assert_eq!(fixture.sign_in.asked.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_short_token_is_used_to_its_end_and_not_asked_for_before() {
    let fixture = Fixture::new(1);
    *fixture.sign_in.lifetime.lock().unwrap() = seconds(20);
    fixture.answer(1, 1).await;
    fixture.clock.advance(seconds(18)).unwrap();
    fixture.answer(1, 2).await;
    assert_eq!(fixture.sign_in.asked.lock().unwrap().len(), 1);

    fixture.clock.advance(seconds(3)).unwrap();
    fixture.answer(1, 3).await;
    assert_eq!(fixture.sign_in.asked.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_token_that_ended_while_the_mac_slept_is_not_used() {
    let fixture = Fixture::new(1);
    fixture.answer(1, 1).await;
    // Only the wall clock moved while the Mac slept.
    fixture
        .clock
        .set_utc(chrono::DateTime::UNIX_EPOCH + seconds(3600));

    fixture.answer(1, 2).await;

    assert_eq!(fixture.portal.sent.lock().unwrap()[1].token, "canary-2");
}

#[tokio::test]
async fn calls_that_come_together_share_one_request_and_two_sessions_never_do() {
    let fixture = Fixture::new(2);
    fixture.sign_in.open.send_replace(false);
    let mut calls = tokio::task::JoinSet::new();
    for id in 0..10 {
        calls.spawn(last(fixture.begin(1 + id % 2, id)));
    }
    settle().await;
    assert_eq!(fixture.sign_in.asked.lock().unwrap().len(), 2);
    fixture.sign_in.open.send_replace(true);

    fixture.drive(calls.join_all()).await;

    let asked = fixture.sign_in.asked.lock().unwrap();
    let sent = fixture.portal.sent.lock().unwrap();
    assert_eq!((asked.len(), sent.len()), (2, 10));
    for call in sent.iter() {
        let number = token_number(&call.token);
        assert!(
            call.url
                .contains(asked[number - 1].session.workspace_id.as_str())
        );
    }
}

#[tokio::test]
async fn a_token_asked_for_a_session_that_changes_meanwhile_is_never_used() {
    for (after, runs) in [
        (Err(SessionUnavailable::SessionEnded), false),
        (Err(SessionUnavailable::EnrollmentEnded), false),
        (Ok(standing(1, 2, 1)), true),
        (Ok(standing(1, 1, 2)), true),
    ] {
        let fixture = Fixture::new(1);
        fixture.sign_in.open.send_replace(false);
        let waiting = tokio::spawn(last(fixture.begin(1, 1)));
        settle().await;
        fixture.mac.set(1, after.clone());
        fixture.sign_in.open.send_replace(true);

        let answer = fixture.drive(waiting).await.unwrap();

        let sent = fixture.portal.sent.lock().unwrap();
        assert!(
            sent.iter().all(|call| call.token != "canary-1"),
            "{after:?}"
        );
        assert_eq!(sent.len(), usize::from(runs), "{after:?}");
        assert_eq!(answer["result"]["isError"].is_null(), runs, "{answer}");
    }
}

#[tokio::test]
async fn a_token_is_thrown_away_when_its_session_ends_and_a_request_under_way_is_given_up() {
    let fixture = Fixture::new(2);
    let relay = fixture.relay.clone();
    let watching = tokio::spawn(async move { relay.discard_tokens_of_ended_sessions().await });
    fixture.answer(1, 1).await;
    fixture.sign_in.open.send_replace(false);
    let asking = tokio::spawn(last(fixture.begin(2, 1)));
    settle().await;
    assert_eq!(fixture.relay.held_tokens(), 2);

    // A lost link alone throws nothing away.
    fixture
        .mac
        .set(1, Err(SessionUnavailable::CentralNotConnected));
    settle().await;
    assert_eq!(fixture.relay.held_tokens(), 2);
    fixture.mac.set(1, Err(SessionUnavailable::SessionEnded));
    fixture.mac.set(2, Err(SessionUnavailable::SessionEnded));
    settle().await;

    assert_eq!(fixture.relay.held_tokens(), 0);
    let answer = asking.await.unwrap();
    assert!(sentence(&answer).contains("ended this session"), "{answer}");
    watching.abort();
}

#[tokio::test]
async fn a_call_waits_ten_seconds_for_a_starting_session() {
    // Bound and registered in time.
    let fixture = Fixture::new(0);
    let (bind, bound) = tokio::sync::oneshot::channel();
    let started = tokio::spawn(last(fixture.relay.call(
        Box::pin(async { bound.await.ok() }),
        call(1, "tracker__add"),
        fixture.stopping.clone(),
    )));
    settle().await;
    fixture.clock.advance(seconds(4)).unwrap();
    bind.send(owner(1)).unwrap();
    settle().await;
    fixture.clock.advance(seconds(5)).unwrap();
    fixture.mac.set(1, Ok(standing(1, 1, 1)));
    assert!(started.await.unwrap()["result"]["isError"].is_null());

    // Never registered, and never bound.
    let never_bound: CallingSession = Box::pin(std::future::pending());
    for caller in [never_bound, Box::pin(std::future::ready(Some(owner(2))))] {
        let began = fixture.clock.monotonic_now();
        let answer = fixture
            .drive(last(fixture.relay.call(
                caller,
                call(2, "tracker__add"),
                fixture.stopping.clone(),
            )))
            .await;
        assert!(sentence(&answer).contains("not registered with Switchboard yet"));
        assert_eq!(
            fixture
                .clock
                .monotonic_now()
                .saturating_duration_since(began),
            seconds(10)
        );
    }
    // Given up before it had an id.
    let answer = fixture
        .drive(last(fixture.relay.call(
            Box::pin(std::future::ready(None)),
            call(3, "tracker__add"),
            fixture.stopping.clone(),
        )))
        .await;
    assert!(sentence(&answer).contains("ended this session's start"));
}

#[tokio::test]
async fn every_reason_a_session_has_no_place_says_what_to_do() {
    for (reason, told) in [
        (SessionUnavailable::MacNotEnrolled, "codex-router enroll"),
        (SessionUnavailable::EnrollmentEnded, "codex-router enroll"),
        (SessionUnavailable::SessionEnded, "new session"),
        (SessionUnavailable::EarlierEnrollment, "new session"),
        (
            SessionUnavailable::CentralNotConnected,
            "connects again by itself",
        ),
        (SessionUnavailable::RouterStopping, "after its restart"),
        (SessionUnavailable::StoreUnreadable, "Try again once"),
    ] {
        let fixture = Fixture::new(0);
        fixture.mac.set(1, Err(reason));
        let answer = fixture.answer(1, 1).await;
        assert!(sentence(&answer).contains(told), "{reason:?}: {answer}");
        assert!(fixture.sign_in.asked.lock().unwrap().is_empty());
    }
    let fixture = Fixture::new(1);
    *fixture.mac.refusal.lock().unwrap() = Some(MachineTokenRefusal::EnrollmentEnded);
    assert!(sentence(&fixture.answer(1, 1).await).contains("codex-router enroll"));
}

#[tokio::test]
async fn fifty_sessions_queue_for_sign_in_and_none_is_refused() {
    let fixture = Fixture::new(50);
    let mut calls = tokio::task::JoinSet::new();
    for session in 1..=50 {
        calls.spawn(last(fixture.begin(session, 1)));
    }

    let answers = fixture.drive(calls.join_all()).await;

    assert!(
        answers
            .iter()
            .all(|answer| answer["result"]["isError"].is_null())
    );
    let asked = fixture.sign_in.asked.lock().unwrap();
    assert_eq!(asked.len(), 50);
    for window in asked.windows(21) {
        assert!(window[20].at.saturating_duration_since(window[0].at) >= seconds(60));
    }
}

#[tokio::test]
async fn a_changed_portal_address_gets_no_token() {
    let fixture = Fixture::new(2);
    fixture.answer(1, 1).await;
    *fixture.sign_in.portal.lock().unwrap() = "https://other.example".to_owned();

    let answer = fixture.answer(2, 1).await;

    assert!(sentence(&answer).contains("another address"), "{answer}");
    assert_eq!(fixture.portal.sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn no_answer_and_no_debug_output_shows_a_token() {
    let fixture = Fixture::new(1);
    let mut shown = Vec::new();
    for exchange in [
        PortalExchange::AnswerLost,
        PortalExchange::RequestRefused { status: 404 },
    ] {
        fixture
            .portal
            .next
            .lock()
            .unwrap()
            .push_back(Next::Exchange(exchange));
        shown.push(fixture.answer(1, 1).await.to_string());
    }
    shown.push(format!("{:?}", text("canary-debug")));
    assert!(
        shown.iter().all(|text| !text.contains("canary")),
        "{shown:?}"
    );
}

/// Ends, new runs, renewals, refusals and calls in any order.
#[test]
fn no_call_goes_out_twice_or_with_another_sessions_token() {
    let mut reached = ReachTracker::new(&[
        "a refused caller was asked again",
        "a lost answer was not asked again",
        "a session ended while its token was asked for",
        "the run changed while a token was asked for",
    ]);
    hegel::Hegel::new(|case| any_order(&case, &mut reached))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    eprintln!("{reached:?}");
    reached.assert_all_reached();
}

fn any_order(case: &hegel::TestCase, reached: &mut ReachTracker) {
    // Free steps seldom meet a request under way, so half of the histories begin with a call that
    // waits for its token (12) and then the end of its session (5) or a new run (6).
    let mut steps = match case.draw(gs::integers::<u8>().max_value(3)) {
        0 => vec![12, 5],
        1 => vec![12, 6],
        _ => Vec::new(),
    };
    steps.extend(case.draw(gs::vecs(gs::integers::<u8>().max_value(12)).max_size(30)));
    let picks = case.draw(
        gs::vecs(gs::integers::<u8>().max_value(2))
            .min_size(32)
            .max_size(32),
    );
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let fixture = Fixture::new(3);
            let relay = fixture.relay.clone();
            let watching =
                tokio::spawn(async move { relay.discard_tokens_of_ended_sessions().await });
            let mut calls = tokio::task::JoinSet::new();
            let mut run = 1;
            let mut overtaken = Vec::new();
            for (index, (step, pick)) in steps.iter().zip(&picks).enumerate() {
                let session = u32::from(*pick) + 1;
                match step {
                    0..=4 => {
                        calls.spawn(last(fixture.begin(session, u32::try_from(index).unwrap())));
                    }
                    5 => {
                        let label = "a session ended while its token was asked for";
                        // One that is being asked for, if there is one.
                        let session = (1..=3)
                            .find(|number| !fixture.sign_in.asking_for(*number).is_empty())
                            .unwrap_or(session);
                        let asking = fixture.sign_in.asking_for(session);
                        overtaken.extend(asking.into_iter().map(|number| (number, label)));
                        fixture
                            .mac
                            .set(session, Err(SessionUnavailable::SessionEnded));
                    }
                    6 => {
                        run += 1;
                        for number in 1..=3 {
                            // An ended session is not begun again, so its request is counted once.
                            let label = "the run changed while a token was asked for";
                            let asking = fixture.sign_in.asking_for(number);
                            overtaken.extend(asking.into_iter().map(|number| (number, label)));
                            fixture.mac.set(number, Ok(standing(number, run, 1)));
                        }
                    }
                    7 => fixture
                        .portal
                        .next
                        .lock()
                        .unwrap()
                        .push_back(Next::Exchange(PortalExchange::CallerRefused)),
                    8 => fixture
                        .portal
                        .next
                        .lock()
                        .unwrap()
                        .push_back(Next::Exchange(PortalExchange::AnswerLost)),
                    9 => fixture.clock.advance(seconds(271)).unwrap(),
                    10 => {
                        fixture.sign_in.open.send_replace(false);
                    }
                    11 => {
                        fixture.sign_in.open.send_replace(true);
                    }
                    // A call that has to wait for its token while the next steps come.
                    _ => {
                        fixture.sign_in.open.send_replace(false);
                        calls.spawn(last(fixture.begin(session, u32::try_from(index).unwrap())));
                        settle().await;
                    }
                }
                if index % 3 == 0 {
                    settle().await;
                }
            }
            fixture.sign_in.open.send_replace(true);
            fixture.drive(calls.join_all()).await;
            watching.abort();

            let asked = fixture.sign_in.asked.lock().unwrap();
            let mut accepted = BTreeMap::<String, usize>::new();
            for call in fixture.portal.sent.lock().unwrap().iter() {
                let number = token_number(&call.token);
                assert_eq!(call.standing.as_ref(), Some(&asked[number - 1].session));
                *accepted.entry(call.id.to_string()).or_default() += usize::from(!call.refused);
            }
            assert!(accepted.values().all(|count| *count <= 1), "{accepted:?}");
            let sent = fixture.portal.sent.lock().unwrap();
            for call in sent.iter() {
                let again = sent.iter().filter(|other| other.id == call.id).count();
                if call.refused && accepted[&call.id.to_string()] == 1 {
                    assert_eq!(again, 2);
                    reached.mark("a refused caller was asked again");
                }
                if call.lost {
                    assert_eq!(
                        sent.iter()
                            .rfind(|other| other.id == call.id)
                            .unwrap()
                            .token,
                        call.token
                    );
                    reached.mark("a lost answer was not asked again");
                }
            }
            for (number, label) in overtaken {
                assert!(
                    sent.iter().all(|call| token_number(&call.token) != number),
                    "{label}"
                );
                reached.mark(label);
            }
        });
}

#[tokio::test]
async fn a_stopping_router_says_whether_the_call_was_sent() {
    let fixture = Fixture::new(1);
    fixture.sign_in.open.send_replace(false);
    let unsent = tokio::spawn(last(fixture.begin(1, 1)));
    settle().await;
    fixture.stopping.cancel();
    assert!(sentence(&unsent.await.unwrap()).contains("was not run: the Router is stopping"));

    let fixture = Fixture::new(1);
    fixture
        .portal
        .next
        .lock()
        .unwrap()
        .push_back(Next::WaitForApproval);
    let sent = tokio::spawn(last(fixture.begin(1, 1)));
    settle().await;
    fixture.stopping.cancel();
    assert!(sentence(&sent.await.unwrap()).starts_with("It is not known whether tracker__add ran"));
}

/// Every call that waited for the request has left when it ends.
#[tokio::test]
async fn a_request_nobody_waited_for_leaves_no_old_answer_behind() {
    for (refusal, wait) in [
        (Some(SignInRefusal::OrganizationRefused), 3600),
        (Some(SignInRefusal::OrganizationRefused), 0),
        (None, 3600),
    ] {
        let fixture = Fixture::new(1);
        fixture.sign_in.open.send_replace(false);
        let left = tokio::spawn(last(fixture.begin(1, 1)));
        settle().await;
        left.abort();
        settle().await;
        fixture.sign_in.next.lock().unwrap().extend(refusal);
        fixture.sign_in.open.send_replace(true);
        settle().await;
        fixture.clock.advance(seconds(wait)).unwrap();

        let answer = fixture.answer(1, 2).await;

        assert!(
            answer["result"]["isError"].is_null(),
            "{refusal:?} {wait}: {answer}"
        );
        let sent = fixture.portal.sent.lock().unwrap();
        assert_eq!((sent.len(), sent[0].token.as_str()), (1, "canary-2"));
    }
}

#[tokio::test]
async fn a_short_loss_of_the_link_ends_neither_the_request_nor_the_token() {
    let fixture = Fixture::new(1);
    fixture.sign_in.open.send_replace(false);
    let relay = fixture.relay.clone();
    let watching = tokio::spawn(async move { relay.discard_tokens_of_ended_sessions().await });
    let waiting = [1, 2].map(|id| tokio::spawn(last(fixture.begin(1, id))));
    settle().await;
    fixture
        .mac
        .set(1, Err(SessionUnavailable::CentralNotConnected));
    settle().await;
    fixture.mac.set(1, Ok(standing(1, 1, 1)));
    fixture.sign_in.open.send_replace(true);
    for call in waiting {
        assert!(call.await.unwrap()["result"]["isError"].is_null());
    }

    // The request ends while the link is away; the calls run when it is back.
    fixture.clock.advance(seconds(280)).unwrap();
    fixture.sign_in.open.send_replace(false);
    let waiting = [3, 4].map(|id| tokio::spawn(last(fixture.begin(1, id))));
    settle().await;
    fixture
        .mac
        .set(1, Err(SessionUnavailable::CentralNotConnected));
    fixture.sign_in.open.send_replace(true);
    settle().await;
    assert_eq!(fixture.portal.sent.lock().unwrap().len(), 2);
    fixture.mac.set(1, Ok(standing(1, 1, 1)));
    for call in waiting {
        assert!(call.await.unwrap()["result"]["isError"].is_null());
    }
    assert_eq!(fixture.sign_in.asked.lock().unwrap().len(), 2);
    watching.abort();
}

/// A call that waits to try the Portal again when the link goes.
async fn call_about_to_repeat() -> (Fixture, tokio::task::JoinHandle<serde_json::Value>) {
    let fixture = Fixture::new(1);
    fixture
        .portal
        .next
        .lock()
        .unwrap()
        .push_back(Next::Exchange(PortalExchange::NotSent));
    let call = tokio::spawn(last(fixture.begin(1, 1)));
    settle().await;
    assert_eq!(fixture.portal.sent.lock().unwrap().len(), 1);
    fixture
        .mac
        .set(1, Err(SessionUnavailable::CentralNotConnected));
    fixture.clock.advance(seconds(5)).unwrap();
    settle().await;
    assert!(!call.is_finished());
    (fixture, call)
}

#[tokio::test]
async fn a_link_that_goes_before_a_repeat_and_comes_back_does_not_end_the_call() {
    let (fixture, call) = call_about_to_repeat().await;
    fixture.clock.advance(seconds(9)).unwrap();
    settle().await;
    assert!(!call.is_finished());

    fixture.mac.set(1, Ok(standing(1, 1, 1)));

    assert!(call.await.unwrap()["result"]["isError"].is_null());
    assert_eq!(fixture.portal.sent.lock().unwrap().len(), 2);
    assert_eq!(fixture.sign_in.asked.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_link_that_stays_away_before_a_repeat_ends_the_call_after_ten_seconds() {
    let (fixture, call) = call_about_to_repeat().await;

    fixture.clock.advance(seconds(10)).unwrap();

    let answer = call.await.unwrap();
    assert!(sentence(&answer).contains("no connection to Switchboard"));
    assert_eq!(fixture.portal.sent.lock().unwrap().len(), 1);
    assert_eq!(fixture.relay.held_tokens(), 1);
}

#[tokio::test]
async fn an_unmade_wait_is_not_told_as_a_repeat() {
    let long = Some(seconds(600));
    let fixture = Fixture::new(1);
    fixture
        .portal
        .next
        .lock()
        .unwrap()
        .push_back(Next::Exchange(PortalExchange::Busy { retry_after: long }));
    let portal = fixture.answer(1, 1).await;
    fixture.clock.advance(seconds(300)).unwrap();
    fixture
        .sign_in
        .next
        .lock()
        .unwrap()
        .push_back(SignInRefusal::TryLater { retry_after: long });
    let sign_in = fixture.answer(1, 2).await;
    for answer in [&portal, &sign_in] {
        assert!(
            sentence(answer).contains("asked for a longer wait"),
            "{answer}"
        );
        assert!(sentence(answer).contains("Try again in 600 seconds"));
        assert!(!sentence(answer).contains("tried again"));
    }
}
