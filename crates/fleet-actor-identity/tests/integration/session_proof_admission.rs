use fleet_identity_protocol::{
    EndFleetSession, EndSessionTarget, PresentedSessionSecret, RouterEndCause, SessionProofRefusal,
};

use super::{
    enrollment_endings::replace_enrollment,
    fixtures::{Operation, SessionStoreFixture, id, presented, register, registered},
    session_requests::fixture_address,
};

async fn binding_state(store: &SessionStoreFixture, id: &str) -> String {
    sqlx::query_scalar(
        "SELECT secret_binding_state FROM actor_machine_sessions WHERE central_session_id = ?",
    )
    .bind(id)
    .fetch_one(&mut store.open().await)
    .await
    .unwrap()
}

#[tokio::test]
async fn link_proof_checks_the_bound_address_and_refuses_before_confirming() {
    let mut store = SessionStoreFixture::new().await;
    let caller = store.capture_connection(0).await;
    let (session, secret) = registered(
        store
            .apply(Operation::Register(register("bound")), 0)
            .await
            .unwrap(),
    );
    let (_, wrong_secret) = registered(
        store
            .apply(Operation::Register(register("other")), 0)
            .await
            .unwrap(),
    );
    let address = fixture_address(&store.caller.machine_id, "bound");
    let other_address = fixture_address(&store.caller.machine_id, "other");
    let absent = id(990).parse().unwrap();
    let cases = [
        (
            &absent,
            PresentedSessionSecret::Nothing {},
            &other_address,
            SessionProofRefusal::NoSecret,
        ),
        (
            &absent,
            presented(&secret),
            &address,
            SessionProofRefusal::NoSuchSession,
        ),
        (
            &session,
            presented(&secret),
            &other_address,
            SessionProofRefusal::NoSuchSession,
        ),
        (
            &session,
            presented(&wrong_secret),
            &address,
            SessionProofRefusal::WrongSecret,
        ),
    ];
    for (proof_id, presented, claimed, expected) in cases {
        let result = store
            .authenticate_link_session(&caller, proof_id, &presented, claimed, 1)
            .await
            .unwrap();
        assert_eq!(result.err(), Some(expected));
        assert_eq!(binding_state(&store, session.as_str()).await, "unconfirmed");
    }

    let admitted = store
        .authenticate_link_session(&caller, &session, &presented(&secret), &address, 2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(admitted.address(), &address);
    assert_eq!(admitted.scoped_session().session_id, session);
    assert_eq!(binding_state(&store, session.as_str()).await, "confirmed");

    store
        .apply(
            Operation::End(EndFleetSession {
                target: EndSessionTarget::CentralId {
                    session_id: session.clone(),
                    attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
                },
                cause: RouterEndCause::EndedForGood {},
            }),
            3,
        )
        .await
        .unwrap();
    let result = store
        .authenticate_link_session(&caller, &session, &presented(&wrong_secret), &address, 4)
        .await
        .unwrap();
    assert_eq!(result.err(), Some(SessionProofRefusal::SessionEnded));
}

#[tokio::test]
async fn a_stored_active_session_of_a_replaced_enrollment_refuses_before_secret_matching() {
    let mut store = SessionStoreFixture::new().await;
    let (session, secret) = registered(
        store
            .apply(Operation::Register(register("prior")), 0)
            .await
            .unwrap(),
    );
    let address = fixture_address(&store.caller.machine_id, "prior");
    replace_enrollment(&mut store, "owner", "2026-11-22T10:00:00.002Z").await;
    let caller = store.capture_connection(3).await;

    let result = store
        .authenticate_link_session(&caller, &session, &presented(&secret), &address, 3)
        .await
        .unwrap();

    assert_eq!(result.err(), Some(SessionProofRefusal::SessionEnded));
    assert_eq!(binding_state(&store, session.as_str()).await, "unconfirmed");
}
