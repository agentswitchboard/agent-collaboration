//! R34 through admitted requests, owning storage and the host's actual alarm driver.
use super::super::{Statement, support::*};
use collaboration_central_core::WorkspaceCaller;
use router_clock::ClockNow as _;

use router_clock::RuntimeClock;
use workspace_model as m;
use workspace_model::central_mail::{
    CentralMailAnswer as Answer, CentralMailOperation as Op, CentralMailRefusal as Refusal,
    CentralMailRequest, CentralMailResult as Result, MessageBody, TimingRequirement,
};

fn now(f: &Fixture) -> m::Timestamp {
    f.clock.utc_now()
}
async fn advance_to(f: &Fixture, at: m::Timestamp) {
    let delta = at - now(f);
    f.advance(delta.to_std().unwrap()).await;
}
/// Advances to `at` and waits for the host's driver to complete that alarm.
/// The move holds the clock's gate: it waits for every held drive, so a drive
/// from an earlier clock position cannot finish after the move and pass for
/// this alarm, and the alarm and counts it reads cannot change under it.
/// Instead of waiting forever it fails loudly when the driver reports a failed
/// drive (its retry is the next mark, which this manual clock never reaches)
/// or re-checks its published alarm and finds it not due at `at`.
async fn dispatch_to(f: &Fixture, at: m::Timestamp) {
    let r = f.host.central(f.caller.organization_id()).await.unwrap();
    let failures = r.runtime().alarm_failures().len();
    let held = f.clock.hold_move().await;
    assert_eq!(
        r.runtime().alarm_failures().len(),
        failures,
        "a drive held across the dispatch to {at} failed: {:?}",
        r.runtime().alarm_failures()
    );
    let published = r.runtime().statement_host().alarm();
    let count = r.runtime().alarm_completion_count();
    held.advance((at - now(f)).to_std().unwrap()).unwrap();
    drop(held);
    let not_due = async {
        match published {
            Some(alarm) if alarm.unix_millis() > at.timestamp_millis() => {
                f.clock
                    .not_due_check_now(f.clock.wall_deadline(alarm))
                    .await;
            }
            _ => std::future::pending().await,
        }
    };
    tokio::select! {
        () = r.runtime().until_alarm_completed(count + 1) => {}
        () = r.runtime().until_alarm_failed(failures + 1) => panic!(
            "the alarm driver failed at {at} instead of completing: {:?}; published alarm {published:?}; due batch {:?}",
            r.runtime().alarm_failures(),
            r.runtime().due_batch_starts()
        ),
        () = not_due => panic!(
            "the published alarm {published:?} is after the dispatch time {at}; due batch {:?}",
            r.runtime().due_batch_starts()
        ),
    }
    assert_eq!(r.runtime().alarm_completion_count(), count + 1);
}
async fn request(f: &Fixture, caller: &WorkspaceCaller, number: u32, operation: Op) -> Result {
    let renewed = f.fresh_caller(caller).await;
    f.host
        .request_central(
            &renewed,
            CentralMailRequest {
                request_id: id(number),
                operation,
            },
        )
        .await
        .unwrap()
}
async fn workspace_request(
    f: &Fixture,
    caller: &WorkspaceCaller,
    workspace: Option<m::WorkspaceId>,
    number: u32,
    operation: m::WorkspaceOperation,
) -> m::WorkspaceReply {
    let renewed = f.fresh_caller(caller).await;
    call(&f.host, &renewed, workspace, number, operation).await
}
fn body() -> m::PostText {
    "timing contract".to_owned().try_into().unwrap()
}

pub(super) async fn exercise_timing_contract(f: &mut Fixture) {
    let owner = f.host.central(f.caller.organization_id()).await.unwrap();
    let runtime = owner.runtime();
    let seed = collaboration_central_conformance::workspace_schema_fixture::fixture_person_actor(
        &runtime.mint().unwrap(),
        &id(39998),
        now(f),
    );
    assert!(matches!(
        runtime.statement_host().run_batch(seed).await.unwrap(),
        central_storage::BatchOutcome::Applied { .. }
    ));
    let mut person = f.caller.clone();
    person = collaboration_central_core::WorkspaceCaller::new(
        person.connection().clone(),
        m::Caller::Person {
            machine_id: f.caller.caller().machine_id().clone(),
            person_id: id(39998),
        },
    )
    .unwrap();
    assert_eq!(
        request(
            f,
            &person,
            39998,
            Op::SetNoticeCadence {
                cadence: m::NoticeCadence::M25
            }
        )
        .await,
        Result::Refused(Refusal::NotSession)
    );
    // Arrange a distinct target, so old queued messages from the reused process cannot mask grouping.
    let mut target = session(&f.caller);
    target.session_id = "timing-direct-target".to_owned().try_into().unwrap();
    let (target_caller, _) = f.bind_fixture_session(target.clone(), &f.workspace).await;
    assert_eq!(
        request(
            f,
            &target_caller,
            40000,
            Op::SetNoticeCadence {
                cadence: m::NoticeCadence::M10
            }
        )
        .await,
        Result::Done(Answer::NoticeCadenceSet {
            cadence: m::NoticeCadence::M10
        })
    );
    let mark = chrono::DateTime::from_timestamp((now(f).timestamp().div_euclid(300) + 1) * 300, 0)
        .unwrap();
    advance_to(f, mark).await;
    for (index, due) in [
        mark + chrono::Duration::seconds(60),
        mark + chrono::Duration::nanoseconds(1),
        mark + chrono::Duration::days(7) + chrono::Duration::minutes(5),
    ]
    .into_iter()
    .enumerate()
    {
        let result = request(
            f,
            &f.caller,
            40001 + u32::try_from(index).unwrap(),
            Op::SetWake {
                target: target.clone(),
                due_at: due,
                text: body(),
            },
        )
        .await;
        let requirement = if index == 2 {
            TimingRequirement::WithinSevenDays
        } else {
            TimingRequirement::FiveMinuteGrid
        };
        assert_eq!(
            result,
            Result::Refused(Refusal::TimingViolation {
                field: "dueAt".into(),
                requirement
            })
        );
    }
    for (index, timing) in [
        serde_json::from_value(serde_json::json!({"kind":"after","seconds":0})).unwrap(),
        serde_json::from_value(serde_json::json!({"kind":"interval","seconds":299})).unwrap(),
        serde_json::from_value(serde_json::json!({"kind":"after","seconds":301})).unwrap(),
        serde_json::from_value(
            serde_json::json!({"kind":"cron","expression":"* * * * *","timezone":"UTC"}),
        )
        .unwrap(),
        serde_json::from_value(
            serde_json::json!({"kind":"cron","expression":"0,7 * * * *","timezone":"UTC"}),
        )
        .unwrap(),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            request(
                f,
                &f.caller,
                40010 + u32::try_from(index).unwrap(),
                Op::SetAutomation {
                    target: target.clone(),
                    timing,
                    text: body()
                }
            )
            .await,
            Result::Refused(Refusal::TimingViolation {
                field: if index < 3 {
                    "timing.seconds"
                } else {
                    "timing.expression"
                }
                .to_owned(),
                requirement: TimingRequirement::FiveMinuteGrid,
            })
        );
    }
    admission_refusals::exercise_refusals(f, &target).await;
    let seven = request(
        f,
        &f.caller,
        40020,
        Op::SetWake {
            target: target.clone(),
            due_at: mark + chrono::Duration::days(7),
            text: body(),
        },
    )
    .await;
    let Result::Done(Answer::WakeSet { wake_id, .. }) = seven else {
        panic!("seven days refused: {seven:?}")
    };
    assert!(matches!(
        request(f, &f.caller, 40021, Op::CancelWake { wake_id }).await,
        Result::Done(_)
    ));
    advance_to(f, mark + chrono::Duration::seconds(143)).await;
    let interval = request(
        f,
        &f.caller,
        40022,
        Op::SetAutomation {
            target: target.clone(),
            timing: serde_json::from_value(serde_json::json!({"kind":"interval","seconds":300}))
                .unwrap(),
            text: body(),
        },
    )
    .await;
    let Result::Done(Answer::AutomationSet {
        automation_id,
        next_due_at: Some(first),
        ..
    }) = interval
    else {
        panic!("interval: {interval:?}")
    };
    assert_eq!(first, mark + chrono::Duration::minutes(5));
    let after = request(
        f,
        &f.caller,
        40023,
        Op::SetAutomation {
            target: target.clone(),
            timing: serde_json::from_value(serde_json::json!({"kind":"after","seconds":300}))
                .unwrap(),
            text: body(),
        },
    )
    .await;
    let Result::Done(Answer::AutomationSet {
        automation_id: after_id,
        next_due_at: Some(first_after),
        ..
    }) = after
    else {
        panic!("after: {after:?}")
    };
    assert_eq!(first_after, mark + chrono::Duration::minutes(10));
    dispatch_to(f, first).await;
    assert!(matches!(
        request(
            f,
            &f.caller,
            40024,
            Op::DisableAutomation {
                automation_id: automation_id.clone()
            }
        )
        .await,
        Result::Done(_)
    ));
    assert!(matches!(
        request(
            f,
            &f.caller,
            40025,
            Op::DisableAutomation {
                automation_id: after_id
            }
        )
        .await,
        Result::Done(_)
    ));
    // Every direct message is immediately queued; no central delivery alarm is scheduled.
    let r = f.host.central(f.caller.organization_id()).await.unwrap();
    let before_direct = r.queued_for_session(&target).await.unwrap();
    assert_eq!(before_direct.messages.len(), 1);
    assert_eq!(
        before_direct.messages[0].body,
        MessageBody::Automation {
            automation_id,
            text: body()
        }
    );
    drop(r);
    let mut second_target = session(&f.caller);
    second_target.session_id = "timing-second-target".to_owned().try_into().unwrap();
    let (second_caller, _) = f
        .bind_fixture_session(second_target.clone(), &f.workspace)
        .await;
    assert!(matches!(
        request(
            f,
            &second_caller,
            39997,
            Op::SetNoticeCadence {
                cadence: m::NoticeCadence::M10
            }
        )
        .await,
        Result::Done(_)
    ));
    let mut direct_ids = Vec::new();
    for index in 0..3 {
        advance_to(f, first + chrono::Duration::seconds(index * 10 + 1)).await;
        let sent = request(
            f,
            &f.caller,
            40030 + u32::try_from(index).unwrap(),
            Op::SendMessage {
                to: target.clone(),
                body: format!("direct {index}").try_into().unwrap(),
                delivery: workspace_model::central_mail::MessageDelivery::Auto,
                reply_to: None,
                sent_at: now(f),
            },
        )
        .await;
        let Result::Done(Answer::Queued { message_id }) = sent else {
            panic!("send: {sent:?}")
        };
        direct_ids.push(message_id);
    }
    let second_send = request(
        f,
        &f.caller,
        40033,
        Op::SendMessage {
            to: second_target.clone(),
            body: "second recipient".to_owned().try_into().unwrap(),
            delivery: workspace_model::central_mail::MessageDelivery::Auto,
            reply_to: None,
            sent_at: now(f),
        },
    )
    .await;
    let Result::Done(Answer::Queued {
        message_id: second_id,
    }) = second_send
    else {
        panic!("second target send")
    };
    let r = f.host.central(f.caller.organization_id()).await.unwrap();
    let earliest_cancel = r
        .runtime()
        .statement_host()
        .read(super::super::Statement {
            sql: "SELECT MIN(cancel_due_at) FROM mail_messages WHERE message_kind='direct' AND state IN ('queued','delivered') AND deadline_settled_at IS NULL",
            args: vec![],
        })
        .await
        .unwrap()
        .rows[0][0]
        .clone();
    let central_storage::SqlValue::Text(earliest_cancel) = earliest_cancel else {
        panic!("each direct message stores its cancel mark")
    };
    assert_eq!(
        r.runtime().statement_host().published_alarm().unwrap(),
        Some(earliest_cancel.parse().unwrap()),
        "delivery never arms the alarm; only the earliest cancel mark does"
    );
    let immediate = r.queued_for_session(&target).await.unwrap();
    assert_eq!(immediate.messages.len(), 4);
    let direct_mark = first + chrono::Duration::minutes(1);
    advance_to(f, direct_mark).await;
    let queue = r.queued_for_session(&target).await.unwrap();
    let mut expected_ids = vec![before_direct.messages[0].message_id.clone()];
    expected_ids.extend(direct_ids.clone());
    expected_ids.sort();
    assert_eq!(
        queue
            .messages
            .iter()
            .map(|message| message.message_id.clone())
            .collect::<Vec<_>>(),
        expected_ids
    );
    let second_queue = r.queued_for_session(&second_target).await.unwrap();
    assert_eq!(second_queue.messages.len(), 1);
    assert_eq!(second_queue.messages[0].message_id, second_id);
    assert_eq!(second_queue.messages[0].target, second_target);
    assert_eq!(
        second_queue.messages[0].state,
        workspace_model::central_mail::MessageState::Queued
    );
    assert_eq!(
        second_queue.messages[0].body,
        MessageBody::Direct {
            body: "second recipient".to_owned().try_into().unwrap(),
            delivery: workspace_model::central_mail::MessageDelivery::Auto,
            reply_to: None,
        }
    );
    let direct: Vec<_> = queue
        .messages
        .iter()
        .filter(|message| direct_ids.contains(&message.message_id))
        .collect();
    assert_eq!(direct.len(), 3);
    assert_eq!(
        direct
            .iter()
            .map(|message| message.message_id.clone())
            .collect::<Vec<_>>(),
        direct_ids
    );
    for (index, message) in direct.iter().enumerate() {
        assert_eq!(
            message.created_at,
            first + chrono::Duration::seconds(i64::try_from(index).unwrap() * 10 + 1)
        );
        assert_eq!(
            message.body,
            MessageBody::Direct {
                body: format!("direct {index}").try_into().unwrap(),
                delivery: workspace_model::central_mail::MessageDelivery::Auto,
                reply_to: None,
            }
        );
    }
    assert_eq!(
        serde_json::from_str::<workspace_model::central_mail::SessionQueue>(
            &serde_json::to_string(&queue).unwrap()
        )
        .unwrap(),
        queue
    );
    assert_eq!(r.queued_for_session(&target).await.unwrap(), queue);
    assert_eq!(
        r.runtime().statement_host().published_alarm().unwrap(),
        Some(earliest_cancel.parse().unwrap()),
        "queued rows must not spin the alarm: it stays at the earliest cancel mark"
    );
    drop(r);
    f.reopen().await;
    let r = f.host.central(f.caller.organization_id()).await.unwrap();
    assert_eq!(r.queued_for_session(&target).await.unwrap(), queue);
    assert_eq!(
        r.queued_for_session(&second_target).await.unwrap(),
        second_queue
    );
    // Two policy writes then old replay: central ledger keeps the newer cadence.
    let first_policy = Op::SetNoticeCadence {
        cadence: m::NoticeCadence::M10,
    };
    request(f, &target_caller, 40040, first_policy.clone()).await;
    request(
        f,
        &target_caller,
        40041,
        Op::SetNoticeCadence {
            cadence: m::NoticeCadence::M25,
        },
    )
    .await;
    assert!(matches!(
        request(f, &target_caller, 40040, first_policy).await,
        Result::Done(Answer::NoticeCadenceSet {
            cadence: m::NoticeCadence::M10
        })
    ));
    let refused = workspace_request(
        f,
        &target_caller,
        Some(f.workspace.clone()),
        40042,
        m::WorkspaceOperation::JoinThread {
            thread_id: id(49999),
            role: m::MemberRole::Observer,
        },
    )
    .await;
    assert!(!matches!(refused.result, m::WorkspaceResult::Done(_)));
    let policy=r.runtime().statement_host().read(Statement{sql:collaboration_central_conformance::canonical_actor_readback!("SELECT notice_cadence FROM canonical_actors WHERE identity LIKE '%timing-direct-target%'"),args:vec![]}).await.unwrap();
    assert_eq!(policy.rows, vec![vec![text("m25")]]);
    drop(r);
    notices::exercise_notice_cadences(f).await;
    stored_validation::exercise_stored_validation(f).await;
    exercise_expiry(f).await;
    review_corrections::exercise_shorter_cadence(f).await;
    notice_receipt_projection::exercise_non_utc_and_terminal_rows(f).await;
    review_corrections::exercise_late_drain(f).await;
    in_flight_drive::exercise_dispatch_settles_an_in_flight_drive(f).await;
    in_flight_drive::exercise_a_clock_move_settles_an_in_flight_drive(f).await;
    review_corrections::exercise_cadence_change_after_clock_rollback(f).await;
}

async fn exercise_expiry(f: &mut Fixture) {
    advance_to(f, now(f) + chrono::Duration::seconds(1)).await;
    let admission = now(f);
    let result = request(
        f,
        &f.caller,
        42000,
        Op::SetAutomation {
            target: session(&f.caller),
            timing: serde_json::from_value(serde_json::json!({"kind":"interval","seconds":300}))
                .unwrap(),
            text: body(),
        },
    )
    .await;
    let Result::Done(Answer::AutomationSet {
        automation_id,
        next_due_at: Some(original_due),
        ..
    }) = result
    else {
        panic!("expiry setup: {result:?}")
    };
    let r = f.host.central(f.caller.organization_id()).await.unwrap();
    let row = r
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT expires_at FROM automation_schedules WHERE automation_id=?",
            args: vec![text(&automation_id)],
        })
        .await
        .unwrap();
    assert_eq!(
        row.rows,
        vec![vec![text(
            (admission + chrono::Duration::days(7))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        )]]
    );
    drop(r);
    dispatch_to(
        f,
        admission + chrono::Duration::days(7) + chrono::Duration::minutes(5),
    )
    .await;
    let r = f.host.central(f.caller.organization_id()).await.unwrap();
    let row=r.runtime().statement_host().read(Statement{sql:"SELECT state,next_due_at,(SELECT COUNT(*) FROM mail_messages WHERE json_extract(body,'$.automation_id')=? OR json_extract(body,'$.automationId')=?) FROM automation_schedules WHERE automation_id=?",args:vec![text(&automation_id),text(&automation_id),text(&automation_id)]}).await.unwrap();
    assert_eq!(
        row.rows,
        vec![vec![
            text("done"),
            central_storage::SqlValue::Null,
            central_storage::SqlValue::Integer(1.try_into().unwrap())
        ]]
    );
    let batch = r.queued_for_session(&session(&f.caller)).await.unwrap();
    let fired:Vec<_>=batch.messages.iter().filter(|message|matches!(&message.body,MessageBody::Automation{automation_id:id,..} if id==&automation_id)).collect();
    assert_eq!(fired.len(), 1);
    assert!(original_due < now(f));
    assert_eq!(fired[0].created_at, now(f));
    assert_eq!(r.after_event().await.unwrap().work.automations_fired, 0);
    drop(r);
    f.reopen().await;
    let r = f.host.central(f.caller.organization_id()).await.unwrap();
    assert_eq!(r.after_event().await.unwrap().work.automations_fired, 0);
    let reopened = r.queued_for_session(&session(&f.caller)).await.unwrap();
    assert_eq!(reopened.messages.iter().filter(|message|matches!(&message.body,MessageBody::Automation{automation_id:id,..}if id==&automation_id)).count(),1);
}

mod daylight_saving;

mod notice_receipt_projection;

mod notices;

mod stored_validation;

mod review_corrections;

mod admission_refusals;

mod in_flight_drive;
