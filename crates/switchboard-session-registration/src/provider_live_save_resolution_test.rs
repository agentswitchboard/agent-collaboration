use crate::{
    registration_fixture::{PARENT_ID, RegistrationFixture, no_central_call, parent},
    registration_state::RegistrationEndDuty,
};
use central_link_protocol::CentralCall;
use router_clock::RuntimeClock;
use std::{future::poll_fn, pin::pin, task::Poll, time::Duration};
use switchboard_session_store_contracts::ProviderRegistrationState;
use tokio_util::sync::CancellationToken;

fn end_duty() -> RegistrationEndDuty {
    RegistrationEndDuty::UncommittedBinding(PARENT_ID.parse().unwrap())
}

#[tokio::test]
async fn four_unanswered_ends_wait_for_another_link_even_after_an_hour() {
    let mut fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    let attachment = fixture.attachment.clone();
    let stopped = CancellationToken::new();
    let target = parent();
    let mut duty = pin!(registrar.finish_live_end(&target, &attachment, end_duty(), &stopped));
    for (index, delay) in [100, 200, 400, 0].into_iter().enumerate() {
        let checkpoint = fixture.clock.wait_checkpoint();
        poll_fn(|cx| {
            assert!(duty.as_mut().poll(cx).is_pending());
            if let Some(call) = fixture.expire_unanswered_call() {
                assert!(matches!(call, CentralCall::EndFleetSession(_)));
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
        assert_eq!(registrar.end_calls_for_test(), index + 1);
        // Consume the lost answer so the timer or link watch is actually armed.
        assert!(
            poll_fn(|cx| Poll::Ready(duty.as_mut().poll(cx)))
                .await
                .is_pending()
        );
        let waits = fixture.clock.wait_registrations_since(checkpoint);
        if delay == 0 {
            assert!(waits.is_empty());
        } else {
            let step = Duration::from_millis(delay);
            assert_eq!(waits.len(), 1);
            assert_eq!(waits[0].deadline, fixture.clock.monotonic_now().after(step));
            fixture.clock.advance(step).unwrap();
        }
    }
    fixture.clock.advance(Duration::from_secs(3600)).unwrap();
    assert!(
        poll_fn(|cx| Poll::Ready(duty.as_mut().poll(cx)))
            .await
            .is_pending()
    );
    assert_eq!(registrar.end_calls_for_test(), 4);
    assert!(fixture.clock.active_waits().is_empty());

    fixture.disconnect();
    fixture.connect();
    fixture
        .drive(duty, |call| fixture.settle_parent(call))
        .await
        .unwrap();
    assert_eq!(registrar.end_calls_for_test(), 5);
    assert!(matches!(
        registrar
            .store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Ended { .. })
    ));
}

#[tokio::test]
async fn an_answered_end_retries_only_the_local_save() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    let mut db = fixture.provider_connection().await;
    sqlx::query(
        "CREATE TRIGGER hold_end BEFORE UPDATE ON provider_session_records
        WHEN NEW.registration_phase='ended' BEGIN SELECT RAISE(ABORT,'held'); END",
    )
    .execute(&mut db)
    .await
    .unwrap();
    let stopped = CancellationToken::new();
    let target = parent();
    let mut duty =
        pin!(registrar.finish_live_end(&target, &fixture.attachment, end_duty(), &stopped));
    let mut calls = 0;
    for millis in [100, 200, 400] {
        let delay = Duration::from_millis(millis);
        let deadline = fixture.clock.monotonic_now().after(delay);
        fixture.drive(async {
            tokio::select! {
                result = &mut duty => panic!("ended while the local save was held: {result:?}"),
                () = fixture.clock.not_due_check_now(deadline) => {}
            }
        }, |call| {
            calls += 1;
            fixture.settle_parent(call)
        }).await;
        assert_eq!(calls, 1);
        fixture.clock.advance(delay).unwrap();
    }
    sqlx::query("DROP TRIGGER hold_end")
        .execute(&mut db)
        .await
        .unwrap();
    fixture.drive(duty, no_central_call).await.unwrap();
    assert_eq!(registrar.end_calls_for_test(), 1);
    assert!(matches!(
        registrar
            .store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Ended { .. })
    ));
}
