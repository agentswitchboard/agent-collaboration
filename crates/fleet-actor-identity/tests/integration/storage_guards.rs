use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use central_storage::StoreFailure;
use fleet_actor_identity::{SessionCallOutcome, SessionServiceError};
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, RegisterFleetSessionReply,
    RegisterSessionRefusal, RouterEndCause,
};
use sha2::{Digest, Sha512};

use super::fixtures::{
    Operation, Receipt, SessionStoreFixture, answered_register, delegate, register, registered,
};

#[tokio::test]
async fn only_the_secrets_hash_is_stored_and_answers_without_a_new_secret_survive_entropy_failure()
{
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    let (session_id, secret) = registered(
        store
            .apply(Operation::Register(register("agent-a")), 0)
            .await
            .unwrap(),
    );
    let mut connection = store.open().await;
    let stored: String = sqlx::query_scalar(
        "SELECT secret_hash FROM actor_machine_sessions WHERE central_session_id=?",
    )
    .bind(session_id.as_str())
    .fetch_one(&mut connection)
    .await
    .unwrap();
    store.refuse_future_secrets();

    // Act
    let mut unnamed = register("agent-b");
    unnamed.workspace_id = None;
    let refusal = store.apply(Operation::Register(unnamed), 1).await.unwrap();
    let needs_secret = store
        .apply(Operation::Register(register("agent-b")), 2)
        .await;
    let ended = store
        .apply(
            Operation::End(EndFleetSession {
                target: EndSessionTarget::CentralId {
                    session_id,
                    attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
                },
                cause: RouterEndCause::EndedForGood {},
            }),
            3,
        )
        .await
        .unwrap();

    // Assert
    assert_eq!(stored.len(), 86);
    assert_eq!(stored, URL_SAFE_NO_PAD.encode(Sha512::digest([1_u8; 32])));
    assert_ne!(stored, secret.expose_secret());
    assert_eq!(
        refusal,
        answered_register(RegisterFleetSessionReply::Refused {
            reason: RegisterSessionRefusal::WorkspaceRequired {},
        })
    );
    assert!(matches!(
        needs_secret,
        Err(SessionServiceError::SecretUnavailable)
    ));
    assert!(matches!(
        ended,
        Receipt::End(SessionCallOutcome::Answered(
            EndFleetSessionReply::Settled { .. }
        ))
    ));
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM actor_machine_sessions")
            .await,
        1
    );
}

#[tokio::test]
async fn a_legacy_session_hash_is_corrupt_even_for_the_correct_secret()
-> Result<(), Box<dyn std::error::Error>> {
    let mut store = SessionStoreFixture::new().await;
    let (parent, secret) = registered(
        store
            .apply(Operation::Register(register("parent")), 0)
            .await?,
    );
    let legacy = URL_SAFE_NO_PAD.encode([0_u8; 32]);
    if legacy.len() != 43 {
        return Err("legacy fixture must be 43 characters".into());
    }
    sqlx::query("UPDATE actor_machine_sessions SET secret_hash=?")
        .bind(legacy)
        .execute(&mut store.open().await)
        .await?;

    let child = delegate("child", &parent, &secret, None);
    if !matches!(
        store.apply(Operation::Register(child), 1).await,
        Err(SessionServiceError::Store(StoreFailure::Corrupt { .. }))
    ) {
        return Err("expected a corrupt stored session for the old hash width".into());
    }
    Ok(())
}

#[tokio::test]
async fn a_delegate_insert_failure_rolls_back_every_row_and_the_parents_confirmation() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    let (parent, secret) = registered(
        store
            .apply(Operation::Register(register("parent")), 0)
            .await
            .unwrap(),
    );
    let child = delegate("child", &parent, &secret, None);
    let actors_before = store.count("SELECT COUNT(*) FROM actor_identities").await;
    store
        .execute(
            "CREATE TRIGGER fail_delegate BEFORE INSERT ON actor_delegates BEGIN SELECT RAISE(ABORT, 'fixture'); END",
            &[],
        )
        .await;

    // Act
    let failed = store.apply(Operation::Register(child.clone()), 2).await;
    let actors_after_failure = store.count("SELECT COUNT(*) FROM actor_identities").await;
    let parent_binding = store
        .text("SELECT secret_binding_state FROM actor_machine_sessions")
        .await;
    store.execute("DROP TRIGGER fail_delegate", &[]).await;
    let retried = store.apply(Operation::Register(child), 3).await.unwrap();

    // Assert
    assert!(matches!(
        failed,
        Err(SessionServiceError::Store(StoreFailure::Unavailable)),
    ));
    assert_eq!(actors_after_failure, actors_before);
    assert_eq!(parent_binding, "unconfirmed");
    registered(retried);
    assert_eq!(store.count("SELECT COUNT(*) FROM actor_delegates").await, 1);
    assert_eq!(
        store
            .count(
                "SELECT COUNT(*) FROM actor_machine_sessions WHERE secret_binding_state='confirmed'"
            )
            .await,
        1,
        "the parent's first use of its secret confirmed it"
    );
}
