use super::super::{m, support::*};
use super::direct_receipt_sequences::queue_direct;
use super::engine_probe_support::{Runtime, integer, runtime as central_for_fixture};
use central_storage::{
    AlarmUpdate, BatchOutcome, CorruptReason, GuardedStatement, RowExpectation, Statement,
    StatementBatch,
};
use fleet_contracts::mail_link::{MailReceiptSettlement, WindowedDeliveryDecision};
use router_clock::RuntimeClock;
use workspace_model::central_mail::{
    CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult,
    MessageDelivery, MessageStatus, ReceiptKind,
};

#[tokio::test]
async fn only_the_original_sender_can_read_direct_message_status() {
    let fixture = Fixture::new().await;
    let runtime = fixture
        .host
        .central(fixture.caller.organization_id())
        .await
        .unwrap();
    let send = runtime
        .request_central(
            &fixture.caller,
            CentralMailRequest {
                request_id: id(1550),
                operation: CentralMailOperation::SendMessage {
                    to: session(&fixture.caller),
                    body: "Read this message's status".to_owned().try_into().unwrap(),
                    delivery: MessageDelivery::Auto,
                    reply_to: None,
                    sent_at: fixture.clock.utc_now(),
                },
            },
        )
        .await
        .unwrap();
    let CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) = send else {
        panic!("send did not queue: {send:?}");
    };
    let other_session = workspace_ids::SessionRef {
        session_id: "status-other-session".to_owned().try_into().unwrap(),
        ..session(&fixture.caller)
    };
    let (other_caller, _) = fixture
        .bind_fixture_session(other_session, &fixture.workspace)
        .await;
    let registered = runtime
        .request_central(
            &other_caller,
            CentralMailRequest {
                request_id: id(1551),
                operation: CentralMailOperation::SetNoticeCadence {
                    cadence: m::NoticeCadence::M15,
                },
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        registered,
        CentralMailResult::Done(CentralMailAnswer::NoticeCadenceSet { .. })
    ));

    let status_request = |message_id| m::WorkspaceRequest {
        request_id: None,
        workspace_id: None,
        operation: m::WorkspaceOperation::List {
            query: m::ListQuery::MessageStatus { message_id },
            cursor: m::ListCursor::start(m::ListOrder::OldestFirst),
            limit: 1.try_into().unwrap(),
        },
    };
    let expected = |status| m::WorkspaceResult::Done(m::WorkspaceAnswer::MessageStatus { status });
    let query = status_request(message_id.clone());
    assert_eq!(
        runtime
            .request(&fixture.caller, query.clone())
            .await
            .unwrap()
            .result,
        expected(MessageStatus::Sent {
            deadline_passed: false
        })
    );
    let other = runtime.request(&other_caller, query.clone()).await.unwrap();
    let unknown = runtime
        .request(&fixture.caller, status_request(id(1552)))
        .await
        .unwrap();
    assert_eq!(other, unknown);
    assert_eq!(other.result, expected(MessageStatus::NotFound {}));

    assert_eq!(
        crate::workspace_requests::support::settle_one_receipt(
            &runtime,
            &fixture.caller.connection().attachment(),
            &message_id,
            ReceiptKind::Delivered {
                arrived_at: fixture.clock.utc_now(),
            }
        )
        .await
        .unwrap(),
        MailReceiptSettlement::Applied
    );
    assert_eq!(
        runtime
            .request(&fixture.caller, query)
            .await
            .unwrap()
            .result,
        expected(MessageStatus::Delivered {
            arrived_at: fixture.clock.utc_now(),
            deadline_passed: false
        })
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn unresolved_direct_sender_is_ineligible_without_a_state_change_or_outcome() {
    let fixture = Fixture::new().await;
    let runtime = fixture
        .host
        .central(fixture.caller.organization_id())
        .await
        .unwrap();
    let sender = session(&fixture.caller);
    let response = runtime
        .request_central(
            &fixture.caller,
            CentralMailRequest {
                request_id: id(1553),
                operation: CentralMailOperation::SendMessage {
                    to: sender.clone(),
                    body: "Unresolvable sender fixture".to_owned().try_into().unwrap(),
                    delivery: MessageDelivery::Auto,
                    reply_to: None,
                    sent_at: fixture.clock.utc_now(),
                },
            },
        )
        .await
        .unwrap();
    let CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) = response else {
        panic!("send did not queue: {response:?}");
    };
    let set_sender_kind = |kind: &str| {
        runtime.runtime().statement_host().run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "UPDATE actor_identities SET actor_kind=? WHERE actor_id=(SELECT json_extract(sender,'$.value') FROM mail_messages WHERE message_id=?)",
                    args: vec![text(kind), text(&message_id)],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
    };
    assert!(matches!(
        set_sender_kind("retired-router-component").await.unwrap(),
        BatchOutcome::Applied { .. }
    ));
    let attachment = fixture.caller.connection().attachment();
    assert_corrupt_sender(
        &fixture,
        &runtime,
        &message_id,
        "actor_identities.actor_kind",
    )
    .await;
    let alarm_before = runtime
        .runtime()
        .statement_host()
        .published_alarm()
        .unwrap();
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &message_id)
            .await,
        Ok(WindowedDeliveryDecision::Ineligible)
    ));
    assert_eq!(
        runtime
            .runtime()
            .statement_host()
            .published_alarm()
            .unwrap(),
        alarm_before
    );
    assert!(matches!(
        set_sender_kind("session").await.unwrap(),
        BatchOutcome::Applied { .. }
    ));
    let reply = runtime
        .request(
            &fixture.caller,
            m::WorkspaceRequest {
                request_id: None,
                workspace_id: None,
                operation: m::WorkspaceOperation::List {
                    query: m::ListQuery::MessageStatus { message_id },
                    cursor: m::ListCursor::start(m::ListOrder::OldestFirst),
                    limit: 1.try_into().unwrap(),
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(
        reply.result,
        m::WorkspaceResult::Done(m::WorkspaceAnswer::MessageStatus {
            status: MessageStatus::Sent {
                deadline_passed: false
            },
        })
    );
    assert!(
        runtime
            .runtime()
            .statement_host()
            .read(Statement {
                sql: "SELECT message_id FROM mail_messages WHERE message_kind='deliveryOutcome'",
                args: vec![],
            })
            .await
            .unwrap()
            .rows
            .is_empty()
    );
    fixture.host.close().await;
}

async fn read_stored_offer(
    fixture: &Fixture,
    central: &Runtime,
    message: &workspace_ids::MessageId,
) -> Result<Option<fleet_mail::DirectOffer>, fleet_mail::DirectReadFailure> {
    use collaboration_central_tokio::{NativeDirectMessageStore, ObjectStorage};
    use fleet_mail::{DirectMessageStore, DirectOfferLookup};
    use std::sync::Arc;
    let organization = fixture.caller.organization_id();
    let store = Arc::new(ObjectStorage::new(
        fixture
            .root
            .path()
            .join("central")
            .join(format!("{}.sqlite", organization.as_str())),
        Arc::new(fleet_storage_schema::workspace_migrations::central_migrator()),
    ));
    let mail = NativeDirectMessageStore::new(store.clone(), central.runtime().shared_clock());
    let result = mail
        .read_offer(DirectOfferLookup {
            message_id: message.clone(),
            recipient: fixture.caller.caller().machine_id().clone(),
            now: fixture.clock.utc_now(),
        })
        .await;
    store.close().await;
    result
}

async fn assert_corrupt_sender(
    fixture: &Fixture,
    central: &Runtime,
    message: &workspace_ids::MessageId,
    expected: &str,
) {
    let stored = read_stored_offer(fixture, central, message).await;
    assert!(matches!(
        stored,
        Err(fleet_mail::DirectReadFailure::Corrupt { reason: CorruptReason::BadValue { column } })
            if column == expected
    ));
}

async fn queue_for_sender_read() -> (Fixture, Runtime, workspace_ids::MessageId) {
    let fixture = Fixture::new().await;
    let central = central_for_fixture(&fixture).await;
    let message = queue_direct(&fixture, fixture.clock.utc_now(), 1554).await;
    (fixture, central, message)
}

async fn misclassify_sender(
    central: &Runtime,
    message: &workspace_ids::MessageId,
    identity_kind: &str,
) {
    let outcome = central
        .runtime()
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "UPDATE actor_identities SET actor_kind=? WHERE actor_id=(SELECT json_extract(sender,'$.value') FROM mail_messages WHERE message_id=?)",
                    args: vec![text(identity_kind), text(message)],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(matches!(outcome, BatchOutcome::Applied { .. }));
}

#[tokio::test]
async fn an_owning_direct_offer_rejects_a_missing_sender_actor() {
    let (fixture, central, message) = queue_for_sender_read().await;
    let outcome = central
        .runtime()
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "UPDATE mail_messages SET sender=? WHERE message_id=?",
                    args: vec![
                        text(r#"{"kind":"actor","value":"01890f2e-7b4c-7cc0-98c4-0000000000c1"}"#),
                        text(&message),
                    ],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(matches!(outcome, BatchOutcome::Applied { .. }));

    let offer = central
        .prepare_windowed_delivery(&fixture.caller.connection().attachment(), &message)
        .await;

    assert_corrupt_sender(&fixture, &central, &message, "mail_messages.sender").await;
    assert!(matches!(offer, Ok(WindowedDeliveryDecision::Ineligible)));
    fixture.host.close().await;
}

#[tokio::test]
async fn an_owning_direct_offer_rejects_a_sender_kind_that_disagrees_with_its_subtype() {
    let (fixture, central, message) = queue_for_sender_read().await;
    misclassify_sender(&central, &message, "person").await;

    let offer = central
        .prepare_windowed_delivery(&fixture.caller.connection().attachment(), &message)
        .await;

    assert_corrupt_sender(&fixture, &central, &message, "actor_identities.actor_kind").await;
    assert!(matches!(offer, Ok(WindowedDeliveryDecision::Ineligible)));
    fixture.host.close().await;
}

#[tokio::test]
async fn an_owning_direct_offer_resolves_a_person_without_a_session_outcome() {
    let (fixture, central, message) = queue_for_sender_read().await;
    let person_id: workspace_ids::PersonId =
        "01890f2e-7b4c-7cc0-98c4-0000000000d1".parse().unwrap();
    let person_actor: workspace_model::ActorIdentityId =
        "01890f2e-7b4c-7cc0-98c4-0000000000d2".parse().unwrap();
    let stamp = fixture.clock.utc_now().to_rfc3339();
    let sender =
        serde_json::to_string(&m::central_mail::MessageSender::Actor(person_actor.clone()))
            .unwrap();
    let statements = [
        ("INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) VALUES (?,'person',?,?)", vec![text(&person_actor), text(&stamp), text(&stamp)]),
        ("INSERT INTO actor_persons(actor_id,person_id,created_at,updated_at) VALUES (?,?,?,?)", vec![text(&person_actor), text(&person_id), text(&stamp), text(&stamp)]),
        ("UPDATE mail_messages SET sender=? WHERE message_id=?", vec![text(sender), text(&message)]),
    ].map(|(sql, args)| GuardedStatement { statement: Statement { sql, args }, expect: RowExpectation::Exactly(1) }).into();
    let outcome = central
        .runtime()
        .statement_host()
        .run_batch(StatementBatch {
            statements,
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(matches!(outcome, BatchOutcome::Applied { .. }));

    let offer = read_stored_offer(&fixture, &central, &message)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        offer.sender,
        m::ResolvedSender::Person {
            person_id,
            display_name: None,
        }
    );
    assert!(matches!(
        central
            .prepare_windowed_delivery(&fixture.caller.connection().attachment(), &message,)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ineligible
    ));

    let accepted_at = fixture.clock.utc_now();
    let mark = fleet_mail::message_deadline::direct_receipt_mark(accepted_at, accepted_at).unwrap();
    let _alarm_driver = central
        .runtime()
        .pause_points()
        .hold_engine(fleet_runtime::PausePoint::BeforeDriveGuard, "driver");
    fixture.set_utc(mark).await;
    central.after_event().await.unwrap();

    let stored = central.runtime().statement_host().read(Statement {
        sql: "SELECT state,deadline_settled_at IS NOT NULL,(SELECT COUNT(*) FROM mail_messages WHERE message_kind='deliveryOutcome') FROM mail_messages WHERE message_id=?",
        args: vec![text(&message)],
    }).await.unwrap();
    assert_eq!(stored.rows, [vec![text("queued"), integer(1), integer(0)]]);
    fixture.host.close().await;
}
