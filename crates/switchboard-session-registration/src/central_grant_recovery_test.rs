use crate::registration_fixture::{RegistrationFixture, parent_creator, session_ref};
use central_link_protocol::{CentralCall, CentralCallReply};
use fleet_identity_protocol::{EndFleetSessionReply, EndSessionTarget, RouterEndCause};
use fleet_rpc::Envelope;
use std::cell::Cell;
use switchboard_session_store_contracts::{ProviderRegistrationState, StoredSessionKind};

#[tokio::test]
async fn crash_retires_only_the_grant_launch_and_keeps_the_replacement_link() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let remote = session_ref("remote");
    let legacy = session_ref("legacy");
    for target in [&remote, &legacy] {
        fixture
            .record_launch(
                &registrar,
                target,
                parent_creator(),
                StoredSessionKind::Ordinary {},
            )
            .await;
    }
    drop(registrar);
    let mut db = fixture.provider_connection().await;
    let saved: String = sqlx::query_scalar("SELECT registration_launch_json FROM provider_session_records WHERE target_session_id='legacy'")
        .fetch_one(&mut db).await.unwrap();
    assert!(!saved.contains("central_grant_origin"));
    let mut grant: switchboard_session_store_contracts::ProviderRegistrationLaunch =
        serde_json::from_str(&saved).unwrap();
    assert!(!grant.central_grant_origin);
    grant.central_grant_origin = true;
    let update = sqlx::query("UPDATE provider_session_records SET registration_launch_json=? WHERE target_session_id='remote'")
        .bind(serde_json::to_string(&grant).unwrap()).execute(&mut db).await.unwrap();
    assert_eq!(update.rows_affected(), 1);
    drop(db);

    let registrar = fixture.open_registrar().await;
    let pending = registrar.load_startup_snapshot().await.unwrap();
    let link = fixture.link();
    let closed = Cell::new(false);
    let remaining = fixture
        .drive(
            registrar.recover_startup_rows(&link, pending, &|target| {
                assert_eq!(target, remote);
                assert!(!closed.replace(true));
                std::future::ready(())
            }),
            |call| {
                let CentralCall::EndFleetSession(request) = call else {
                    panic!("unexpected registration retry")
                };
                assert_eq!(
                    request.body.target,
                    EndSessionTarget::Address {
                        agent_session_id: "remote".parse().unwrap()
                    }
                );
                assert_eq!(request.body.cause, RouterEndCause::GivenUp {});
                CentralCallReply::EndFleetSession(Envelope {
                    target: request.target.clone(),
                    body: EndFleetSessionReply::NoSuchSession {},
                })
            },
        )
        .await;
    assert!(closed.get());
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].target, legacy);
    assert_eq!(registrar.registered_link().unwrap(), link);
    drop(registrar);
    let reopened = fixture.open_registrar().await;
    let mut store = reopened.store.lock().await;
    assert!(matches!(
        store.provider_registration_state(&remote).await.unwrap(),
        Some(ProviderRegistrationState::Ended { .. })
    ));
    assert!(matches!(
        store.provider_registration_state(&legacy).await.unwrap(),
        Some(ProviderRegistrationState::Launched { .. })
    ));
}
