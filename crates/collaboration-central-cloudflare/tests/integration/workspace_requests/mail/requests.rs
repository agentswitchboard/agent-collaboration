use super::super::{Statement, support::*};
use workspace_model as m;
use workspace_model::central_mail::{
    CentralMailAnswer as Answer, CentralMailOperation as Operation, CentralMailRefusal as Refusal,
    CentralMailRequest, CentralMailResult as Result,
};

async fn request(
    fixture: &Fixture,
    caller: &FixtureCaller,
    number: u32,
    operation: Operation,
) -> Result {
    fixture
        .host
        .request_central(
            caller,
            CentralMailRequest {
                request_id: id(number),
                operation,
            },
        )
        .await
        .unwrap()
}

fn send(to: workspace_ids::SessionRef, body: &str) -> Operation {
    Operation::SendMessage {
        to,
        body: body.to_owned().try_into().unwrap(),
        delivery: workspace_model::central_mail::MessageDelivery::Auto,
        reply_to: None,
        sent_at: "2100-01-01T00:00:00Z".parse().unwrap(),
    }
}

#[tokio::test]
async fn direct_send_wake_and_schedule_refuse_an_unregistered_session() {
    let fixture = Fixture::new().await;
    let mut unregistered = session(&fixture.caller);
    unregistered.session_id = "unregistered-direct-recipient"
        .to_owned()
        .try_into()
        .unwrap();

    let send_result = request(
        &fixture,
        &fixture.caller,
        909_002,
        send(unregistered.clone(), "Unregistered recipient"),
    )
    .await;
    assert_eq!(
        send_result,
        Result::Refused(Refusal::UnknownSession {
            target: unregistered.clone()
        })
    );

    let wake = Operation::SetWake {
        target: unregistered.clone(),
        due_at: chrono::DateTime::from_timestamp(FIXTURE_NOW + 300, 0).unwrap(),
        text: "still requires a session".to_owned().try_into().unwrap(),
    };
    let schedule = Operation::SetAutomation {
        target: unregistered.clone(),
        timing: serde_json::from_str(r#"{"kind":"after","seconds":300}"#).unwrap(),
        text: "still requires a session".to_owned().try_into().unwrap(),
    };
    let before = stored_wake_schedule_and_message_counts(&fixture).await;
    assert_eq!(
        before,
        [integer(0), integer(0), integer(0)],
        "refused send must create no wake, schedule or message row"
    );
    for (request_id, operation) in [(909_003, wake), (909_004, schedule)] {
        assert_eq!(
            request(&fixture, &fixture.caller, request_id, operation).await,
            Result::Refused(Refusal::UnknownSession {
                target: unregistered.clone()
            }),
        );
        // The refusal stores nothing: no wake, no schedule and no message row.
        assert_eq!(
            stored_wake_schedule_and_message_counts(&fixture).await,
            before,
            "request {request_id} was refused but changed the wake, schedule or message rows"
        );
    }
    fixture.host.close().await;
}

fn integer(value: i64) -> central_storage::SqlValue {
    central_storage::SqlValue::Integer(value.try_into().unwrap())
}

/// `automation_wakes`, `automation_schedules` and `mail_messages` row counts, in that order.
async fn stored_wake_schedule_and_message_counts(
    fixture: &Fixture,
) -> Vec<central_storage::SqlValue> {
    let mut rows = fixture
        .host
        .central(&fixture.caller.organization_id)
        .await
        .statement_host()
        .read(Statement {
            sql: "SELECT (SELECT COUNT(*) FROM automation_wakes), \
                  (SELECT COUNT(*) FROM automation_schedules), \
                  (SELECT COUNT(*) FROM mail_messages)",
            args: vec![],
        })
        .await
        .unwrap()
        .rows;
    assert_eq!(rows.len(), 1);
    rows.remove(0)
}

#[tokio::test]
async fn a_fresh_send_refused_for_clock_does_not_create_its_sender_actor() {
    let fixture = Fixture::new().await;
    let upper_bound = collaboration_central_core::MAX_ALARM_UNIX_MILLIS;
    let valid = m::Timestamp::from_timestamp_millis(upper_bound - 1_000).unwrap();
    let out_of_range = m::Timestamp::from_timestamp_millis(upper_bound + 1_000).unwrap();
    use std::sync::atomic::Ordering;
    fixture
        .clock
        .0
        .store(valid.timestamp_millis(), Ordering::SeqCst);
    let mut caller = relocate_authority(&fixture.host, &fixture.caller).await;
    let mut sender = session(&caller);
    sender.session_id = "fresh-mail-clock-refusal".to_owned().try_into().unwrap();
    caller.caller = m::Caller::Session(sender.clone());
    let central = fixture.host.central(&caller.organization_id).await;
    fixture
        .clock
        .0
        .store(out_of_range.timestamp_millis(), Ordering::SeqCst);
    let store = central.statement_host();
    let actor_facts = || Statement {
        sql: collaboration_central_conformance::canonical_actor_readback!(
            "SELECT actor_identity_id,identity FROM canonical_actors ORDER BY actor_identity_id"
        ),
        args: vec![],
    };
    let before = store.read(actor_facts()).await.unwrap();
    let reply = fixture
        .host
        .request_central(
            &caller,
            CentralMailRequest {
                request_id: id(909005),
                operation: send(sender, "invalid applying time"),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        reply,
        Result::Refused(Refusal::TimeOutOfRange {
            field: "anchorAt".into()
        })
    );
    assert_eq!(store.read(actor_facts()).await.unwrap(), before);
    fixture.host.close().await;
}

#[tokio::test]
async fn direct_mail_replays_expires_and_routes_to_both_machines() {
    let mut fixture = Fixture::new().await;
    let first = session(&fixture.caller);
    let operation = send(first.clone(), "one");
    let answer = request(&fixture, &fixture.caller, 1000, operation.clone()).await;
    assert!(matches!(answer, Result::Done(Answer::Queued { .. })));
    assert_eq!(
        request(&fixture, &fixture.caller, 1000, operation.clone()).await,
        answer
    );
    assert!(matches!(
        request(
            &fixture,
            &fixture.caller,
            1000,
            send(first.clone(), "different")
        )
        .await,
        Result::Refused(Refusal::Workspace(m::RefusalReason::RequestIdReused))
    ));

    let Result::Done(Answer::Queued { message_id }) = &answer else {
        panic!("message not queued")
    };
    let runtime = fixture.host.central(&fixture.caller.organization_id).await;
    let rows = runtime.statement_host().read(Statement { sql: collaboration_central_conformance::canonical_actor_readback!("SELECT sender,target_session,body,(SELECT identity FROM canonical_actors WHERE actor_identity_id=json_extract(mail_messages.sender,'$.value')) FROM mail_messages WHERE message_id=?"), args: vec![text(message_id)] }).await.unwrap();
    let [row] = rows.rows.as_slice() else {
        panic!("expected one direct message: {:?}", rows.rows)
    };
    let [
        central_storage::SqlValue::Text(sender),
        central_storage::SqlValue::Text(target),
        central_storage::SqlValue::Text(body),
        central_storage::SqlValue::Text(identity),
    ] = row.as_slice()
    else {
        panic!("missing direct message or sender identity: {row:?}")
    };
    assert!(matches!(
        serde_json::from_str::<workspace_model::central_mail::MessageSender>(sender).unwrap(),
        workspace_model::central_mail::MessageSender::Actor(_)
    ));
    assert_eq!(
        serde_json::from_str::<m::Identity>(identity).unwrap(),
        m::Identity::AgentSession {
            session: first.clone()
        }
    );
    assert_eq!(
        serde_json::from_str::<workspace_ids::SessionRef>(target).unwrap(),
        first
    );
    assert_eq!(
        serde_json::from_str::<workspace_model::central_mail::MessageBody>(body).unwrap(),
        workspace_model::central_mail::MessageBody::Direct {
            body: "one".to_owned().try_into().unwrap(),
            delivery: workspace_model::central_mail::MessageDelivery::Auto,
            reply_to: None,
        }
    );

    let mut second_caller = fixture.caller.clone();
    let mut second = first.clone();
    second.machine_id = id(1001);
    second.session_id = "second-session".to_owned().try_into().unwrap();
    second_caller.caller = m::Caller::Session(second.clone());
    second_caller = machine_caller(
        fixture.caller.organization_id.clone(),
        second_caller.caller,
        id::<m::WorkspaceId>(1006).to_string(),
        FIXTURE_NOW,
    );
    seed_enrollment(&fixture.host, &second_caller, "[]", FIXTURE_NOW).await;
    assert!(matches!(
        runtime
            .run_batch(central_storage::StatementBatch {
                statements: vec![central_storage::GuardedStatement {
                    statement: Statement {
                        sql: collaboration_central_conformance::REPLACE_FIXTURE_ALLOWANCES_SQL,
                        args: vec![
                            text(serde_json::to_string(&[&fixture.workspace]).unwrap()),
                            text(&second.machine_id),
                        ],
                    },
                    expect: central_storage::RowExpectation::Exactly(1),
                }],
                alarm: central_storage::AlarmUpdate::Unchanged,
            })
            .await
            .unwrap(),
        central_storage::BatchOutcome::Applied { .. },
    ));
    let (second_caller, _) = bind_fixture_session(
        &fixture.host,
        &second_caller,
        second.clone(),
        &fixture.workspace,
    )
    .await;
    // The second enrolled session sends through the same Central owner.
    assert!(matches!(
        request(
            &fixture,
            &second_caller,
            1002,
            send(first.clone(), "registration")
        )
        .await,
        Result::Done(Answer::Queued { .. })
    ));
    assert!(matches!(
        request(&fixture, &second_caller, 1000, operation.clone()).await,
        Result::Refused(Refusal::Workspace(m::RefusalReason::RequestIdReused))
    ));
    assert!(matches!(
        request(
            &fixture,
            &fixture.caller,
            1003,
            send(second.clone(), "remote")
        )
        .await,
        Result::Done(Answer::Queued { .. })
    ));
    let mut unknown = second.clone();
    unknown.machine_id = id(909_001);
    unknown.session_id = "unknown".to_owned().try_into().unwrap();
    assert_eq!(
        request(
            &fixture,
            &fixture.caller,
            1004,
            send(unknown.clone(), "unknown")
        )
        .await,
        Result::Refused(Refusal::UnknownSession { target: unknown })
    );

    fixture
        .clock
        .0
        .fetch_add(86_400_001, std::sync::atomic::Ordering::SeqCst);
    fixture.caller = fresh_auth(&fixture.host, &fixture.caller);
    let after_expiry = request(&fixture, &fixture.caller, 1000, operation).await;
    assert!(matches!(after_expiry, Result::Done(Answer::Queued { .. })));
    assert_ne!(after_expiry, answer);
    fixture
        .clock
        .0
        .fetch_add(86_400_001, std::sync::atomic::Ordering::SeqCst);
    fixture.caller = fresh_auth(&fixture.host, &fixture.caller);
    assert!(matches!(
        request(
            &fixture,
            &fixture.caller,
            1000,
            send(first.clone(), "changed after expiry")
        )
        .await,
        Result::Done(Answer::Queued { .. })
    ));
    let runtime = fixture.host.central(&fixture.caller.organization_id).await;
    let rows = runtime.statement_host().read(Statement { sql: "SELECT target_machine_id, COUNT(*) FROM mail_messages WHERE message_kind='direct' GROUP BY target_machine_id ORDER BY target_machine_id", args: vec![] }).await.unwrap();
    assert_eq!(
        rows.rows,
        vec![
            vec![
                text(first.machine_id),
                central_storage::SqlValue::Integer(4.try_into().unwrap())
            ],
            vec![
                text(second.machine_id),
                central_storage::SqlValue::Integer(1.try_into().unwrap())
            ]
        ]
    );
    super::timing_contract::exercise_timing_contract(&mut fixture).await;
    fixture.host.close().await;
}

#[tokio::test]
async fn lost_answer_has_durable_effect_and_exact_replay() {
    let fixture = Fixture::new().await;
    let runtime = fixture.host.central(&fixture.caller.organization_id).await;
    runtime.lose_reply_after_apply(id(1010));
    let operation = send(session(&fixture.caller), "lost answer");
    assert_eq!(
        request(&fixture, &fixture.caller, 1010, operation.clone()).await,
        Result::OutcomeUnknown
    );
    let rows = runtime.statement_host().read(Statement { sql: "SELECT (SELECT COUNT(*) FROM mail_messages WHERE message_kind='direct'), (SELECT COUNT(*) FROM runtime_request_log WHERE request_id=?)", args: vec![text(id::<m::RequestId>(1010))] }).await.unwrap();
    assert_eq!(
        rows.rows,
        vec![vec![
            central_storage::SqlValue::Integer(1.try_into().unwrap()),
            central_storage::SqlValue::Integer(1.try_into().unwrap())
        ]]
    );
    let replay = request(&fixture, &fixture.caller, 1010, operation.clone()).await;
    assert!(matches!(replay, Result::Done(Answer::Queued { .. })));
    assert_eq!(
        request(&fixture, &fixture.caller, 1010, operation).await,
        replay
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn a_chosen_delivery_and_reply_to_are_stored_in_the_message_body_for_the_recipient_router() {
    let fixture = Fixture::new().await;
    let target = session(&fixture.caller);
    let answer = request(
        &fixture,
        &fixture.caller,
        1050,
        Operation::SendMessage {
            to: target,
            body: "steer this".to_owned().try_into().unwrap(),
            delivery: workspace_model::central_mail::MessageDelivery::Steer,
            reply_to: Some(id(1049)),
            sent_at: "2100-01-01T00:00:00Z".parse().unwrap(),
        },
    )
    .await;
    let Result::Done(Answer::Queued { message_id }) = &answer else {
        panic!("message not queued: {answer:?}")
    };
    let runtime = fixture.host.central(&fixture.caller.organization_id).await;
    let rows = runtime
        .statement_host()
        .read(Statement {
            sql: "SELECT json_extract(body,'$.delivery'),json_extract(body,'$.replyTo') FROM mail_messages WHERE message_id=?",
            args: vec![text(message_id)],
        })
        .await
        .unwrap();
    assert_eq!(
        rows.rows,
        vec![vec![
            text("steer"),
            text(id::<workspace_model::MessageId>(1049))
        ]]
    );
    fixture.host.close().await;
}
