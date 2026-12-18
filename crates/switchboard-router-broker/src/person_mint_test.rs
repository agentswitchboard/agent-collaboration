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
    for _ in 1..10 {
        assert!(matches!(
            request(&service, id(89), &clock).await,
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
            retry_after_ms: Some(500),
            ..
        }
    ));
    clock.advance(Duration::from_millis(500)).unwrap();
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
