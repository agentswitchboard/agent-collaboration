use super::*;
use crate::broker_wire::read_secret_frame;
use router_clock::ManualClock;
use std::time::Duration;
fn id(n: u128) -> Uuid {
    Uuid::from_u128(0x019a3dce200070008000000000000000 + n)
}
struct Provider(Result<(), Reason>);
impl PersonMintPort for Provider {
    fn mint_fresh<'a>(&'a self, machine: &'a MachineId, _: ClockInstant) -> MintFuture<'a> {
        Box::pin(async move {
            self.0?;
            Ok(GatewayUpgrade {
                person_id: id(1),
                organization_id: id(2),
                target_machine_id: machine.as_str().parse().unwrap(),
                jti: id(3),
                url: format!("wss://central.example/v1/organizations/{}/ws/cli", id(2)),
                bearer: Zeroizing::new("abc.de_f.g-h".into()),
            })
        })
    }
}
async fn request(service: &PersonMintService, id: Uuid, clock: &ManualClock) -> Response {
    let mut bytes = Vec::new();
    service
        .deliver(
            &mut bytes,
            id,
            Previous::CentralUnavailable503 {},
            clock.monotonic_now().after(Duration::from_secs(2)),
        )
        .await
        .unwrap();
    read_secret_frame(&mut bytes.as_slice()).await.unwrap()
}
#[tokio::test]
async fn mint_refuses_a_valid_grant_for_a_different_person() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    // The provider returns person 1 in organization 2 for the requested machine.
    let service = PersonMintService::new(
        Some(Arc::new(Provider(Ok(())))),
        id(2),
        id(9),
        clock.clone(),
    );
    assert!(matches!(
        request(&service, id(88), &clock).await,
        Response::Refused {
            reason: Reason::TargetMismatch,
            ..
        }
    ));
}

#[tokio::test]
async fn fresh_remote_mint_after_503_is_single_use_and_charged_even_when_duplicate() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let service = PersonMintService::new(
        Some(Arc::new(Provider(Ok(())))),
        id(2),
        id(1),
        clock.clone(),
    );
    assert!(matches!(
        request(&service, Uuid::nil(), &clock).await,
        Response::Refused {
            reason: Reason::TargetMismatch,
            ..
        }
    ));
    assert!(
        matches!(request(&service,id(88),&clock).await,Response::Minted{target_machine_id,..} if target_machine_id==id(88))
    );
    for _ in 1..3 {
        assert!(matches!(
            request(&service, id(88), &clock).await,
            Response::Refused {
                reason: Reason::AlreadySpent,
                ..
            }
        ));
    }
    assert!(matches!(
        request(&service, id(88), &clock).await,
        Response::Refused {
            reason: Reason::RateLimited,
            retry_after_ms: Some(5000),
            ..
        }
    ));
    clock.advance(Duration::from_millis(5000)).unwrap();
    assert!(matches!(
        request(&service, id(88), &clock).await,
        Response::Refused {
            reason: Reason::AlreadySpent,
            ..
        }
    ));
}
#[tokio::test]
async fn a_failed_first_write_spends_the_jti_and_upstream_refusals_stay_distinct() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let service = PersonMintService::new(
        Some(Arc::new(Provider(Ok(())))),
        id(2),
        id(1),
        clock.clone(),
    );
    let (mut tx, rx) = tokio::io::duplex(4);
    drop(rx);
    assert!(
        service
            .deliver(
                &mut tx,
                id(4),
                Previous::Initial {},
                clock.monotonic_now().after(Duration::from_secs(2))
            )
            .await
            .is_err()
    );
    assert!(matches!(
        request(&service, id(4), &clock).await,
        Response::Refused {
            reason: Reason::AlreadySpent,
            ..
        }
    ));
    for (provider, expected) in [
        (None, Reason::LoginRequired),
        (
            Some(Arc::new(Provider(Err(Reason::ProviderUnavailable))) as Arc<dyn PersonMintPort>),
            Reason::ProviderUnavailable,
        ),
    ] {
        let service = PersonMintService::new(provider, id(2), id(1), clock.clone());
        assert!(
            matches!(request(&service,id(4),&clock).await,Response::Refused{reason,..} if reason==expected)
        );
    }
}

fn limited(result: Result<(), Response>, expected_ms: u64) {
    assert!(matches!(result, Err(Response::Refused {
        reason: Reason::RateLimited, retry_after_ms: Some(ms), ..
    }) if ms == expected_ms));
}

#[test]
fn rejected_mints_neither_spend_the_other_bucket_nor_allocate_targets() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let service = PersonMintService::new(None, id(2), id(1), clock.clone());
    for _ in 0..3 {
        assert!(service.charge(id(10)).is_ok());
    }
    limited(service.charge(id(10)), 5000);
    for _ in 0..3 {
        assert!(service.charge(id(11)).is_ok());
    }
    limited(service.charge(id(12)), 2000);
    assert_eq!(service.state.lock().unwrap().per_target.len(), 2);
    clock.advance(Duration::from_millis(1999)).unwrap();
    limited(service.charge(id(12)), 1);
    clock.advance(Duration::from_millis(1)).unwrap();
    assert!(service.charge(id(12)).is_ok());
    for _ in 0..4 {
        limited(service.charge(id(12)), 2000);
    }
    clock.advance(Duration::from_secs(2)).unwrap();
    assert!(service.charge(id(12)).is_ok());
    clock.advance(Duration::from_secs(1)).unwrap();
    limited(service.charge(id(10)), 1000);
}

#[test]
fn only_admissions_evict_the_least_recently_charged_of_64_targets() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let service = PersonMintService::new(None, id(2), id(1), clock.clone());
    for n in 0..100 {
        if n >= 6 {
            let before = service
                .state
                .lock()
                .unwrap()
                .per_target
                .keys()
                .copied()
                .collect::<Vec<_>>();
            limited(service.charge(id(n)), 2000);
            assert_eq!(
                service
                    .state
                    .lock()
                    .unwrap()
                    .per_target
                    .keys()
                    .copied()
                    .collect::<Vec<_>>(),
                before
            );
            clock.advance(Duration::from_secs(2)).unwrap();
        }
        assert!(service.charge(id(n)).is_ok());
        let state = service.state.lock().unwrap();
        assert!(state.per_target.len() <= 64);
        assert!(state.per_target.contains_key(&id(n)));
    }
    let state = service.state.lock().unwrap();
    assert_eq!(
        state.per_target.keys().copied().collect::<Vec<_>>(),
        (36..100).map(id).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn upstream_rate_limit_cools_down_all_targets_for_ten_seconds() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let refusal = mint_refusal(PersonLinkError::MintRefused(
        axum::http::StatusCode::TOO_MANY_REQUESTS,
    ));
    assert_eq!(refusal, Reason::RateLimited);
    let service = PersonMintService::new(
        Some(Arc::new(Provider(Err(refusal)))),
        id(2),
        id(1),
        clock.clone(),
    );
    assert!(matches!(
        request(&service, id(88), &clock).await,
        Response::Refused {
            reason: Reason::RateLimited,
            retry_after_ms: Some(10_000),
            ..
        }
    ));
    clock.advance(Duration::from_millis(9999)).unwrap();
    assert!(matches!(
        request(&service, id(89), &clock).await,
        Response::Refused {
            reason: Reason::RateLimited,
            retry_after_ms: Some(1),
            ..
        }
    ));
    assert!(
        !service
            .state
            .lock()
            .unwrap()
            .per_target
            .contains_key(&id(89))
    );
    clock.advance(Duration::from_millis(1)).unwrap();
    assert!(service.charge(id(89)).is_ok());
}
