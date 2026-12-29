//! A session's projected title on real SQLite storage (`sessions/DEL-22`,
//! R57, V21 case 2): stored with its registration at number 0, changed only
//! by an update numbered past the stored one on the current attachment.
use fleet_actor_identity::SessionCallOutcome;
use fleet_identity_protocol::{
    AttachmentGeneration, RegisterMode, SessionTitle, TitleSequence, UpdateSessionTitle,
    UpdateSessionTitleReply,
};
use workspace_ids::CentralSessionId;

use super::fixtures::{Operation, Receipt, SessionStoreFixture, id, register, registered};
use super::lifecycle::end_by_id;

fn title(text: &str) -> SessionTitle {
    SessionTitle::try_from(text.to_owned()).unwrap()
}

fn update(session: &CentralSessionId, generation: u64, seq: u64, text: &str) -> Operation {
    Operation::UpdateTitle(title_patch(session, generation, seq, text))
}

fn title_patch(
    session: &CentralSessionId,
    generation: u64,
    seq: u64,
    text: &str,
) -> UpdateSessionTitle {
    UpdateSessionTitle {
        session_id: session.clone(),
        attachment_generation: AttachmentGeneration::try_from(generation).unwrap(),
        title_seq: TitleSequence::try_from(seq).unwrap(),
        title: title(text),
        working_folder: None,
        summary: None,
    }
}

fn answered(receipt: Receipt) -> UpdateSessionTitleReply {
    let Receipt::UpdateTitle(SessionCallOutcome::Answered(reply)) = receipt else {
        panic!("expected an answered title update, got {receipt:?}");
    };
    reply
}

fn applied(seq: u64) -> UpdateSessionTitleReply {
    UpdateSessionTitleReply::Applied {
        title_seq: TitleSequence::try_from(seq).unwrap(),
    }
}

fn stale(current: u64) -> UpdateSessionTitleReply {
    UpdateSessionTitleReply::StaleTitleSeq {
        current_title_seq: TitleSequence::try_from(current).unwrap(),
    }
}

async fn stored(store: &SessionStoreFixture) -> (String, i64) {
    (
        store.text("SELECT title FROM actor_machine_sessions").await,
        store
            .count("SELECT title_seq FROM actor_machine_sessions")
            .await,
    )
}

async fn register_titled(store: &mut SessionStoreFixture, text: &str) -> CentralSessionId {
    let mut request = register("agent-titled");
    request.title = Some(title(text));
    registered(store.apply(Operation::Register(request), 0).await.unwrap()).0
}

#[tokio::test]
async fn untitled_registration_and_ordered_patches_preserve_unspecified_metadata() {
    let mut store = SessionStoreFixture::new().await;
    let mut request = register("agent-with-folder");
    request.working_folder = Some("/project".parse().unwrap());
    request.summary = Some("Initial".parse().unwrap());
    let session = registered(store.apply(Operation::Register(request), 0).await.unwrap()).0;
    let metadata = "SELECT working_folder || ':' || summary FROM actor_machine_sessions";
    assert_eq!(store.text(metadata).await, "/project:Initial");

    for (seq, summary, expected) in [
        (2, Some("Current"), applied(2)),
        (1, Some("Stale"), stale(2)),
        (3, None, applied(3)),
    ] {
        let mut patch = title_patch(&session, 1, seq, "Task");
        patch.summary = summary.map(|value| value.parse().unwrap());
        assert_eq!(
            answered(store.apply(Operation::UpdateTitle(patch), 1).await.unwrap()),
            expected
        );
        assert_eq!(store.text(metadata).await, "/project:Current");
    }
}

#[tokio::test]
async fn registration_stores_its_title_at_zero_and_updates_apply_in_number_order() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    let session = register_titled(&mut store, "first").await;
    assert_eq!(stored(&store).await, ("first".to_owned(), 0));

    // Act: 2 arrives before 1, then the delayed 1, then a repeat of 2.
    let second = answered(
        store
            .apply(update(&session, 1, 2, "third"), 1)
            .await
            .unwrap(),
    );
    let delayed = answered(
        store
            .apply(update(&session, 1, 1, "second"), 2)
            .await
            .unwrap(),
    );
    let repeated = answered(
        store
            .apply(update(&session, 1, 2, "third"), 3)
            .await
            .unwrap(),
    );

    // Assert: the older title never replaces the newer one.
    assert_eq!(second, applied(2));
    assert_eq!(delayed, stale(2));
    assert_eq!(repeated, stale(2));
    assert_eq!(stored(&store).await, ("third".to_owned(), 2));
}

/// A restarted Router counts from 1 again: Central answers its number, and
/// the same title numbered past it applies.
#[tokio::test]
async fn a_restarted_router_learns_the_stored_number_and_continues_past_it() {
    let mut store = SessionStoreFixture::new().await;
    let session = register_titled(&mut store, "a").await;
    for (seq, text) in [(1, "b"), (2, "c"), (3, "d")] {
        assert_eq!(
            answered(
                store
                    .apply(update(&session, 1, seq, text), seq.cast_signed())
                    .await
                    .unwrap()
            ),
            applied(seq)
        );
    }

    let restarted = answered(store.apply(update(&session, 1, 1, "e"), 10).await.unwrap());
    let continued = answered(store.apply(update(&session, 1, 4, "e"), 11).await.unwrap());

    assert_eq!(restarted, stale(3));
    assert_eq!(continued, applied(4));
    assert_eq!(stored(&store).await, ("e".to_owned(), 4));
}

/// An update for another attachment generation, an ended session or an
/// unknown session changes nothing.
#[tokio::test]
async fn only_the_current_attachment_of_a_live_session_takes_a_title() {
    let mut store = SessionStoreFixture::new().await;
    let session = register_titled(&mut store, "kept").await;
    let unknown: CentralSessionId = id(999).parse().unwrap();

    let other_generation = answered(store.apply(update(&session, 2, 1, "x"), 1).await.unwrap());
    let missing = answered(store.apply(update(&unknown, 1, 1, "x"), 2).await.unwrap());
    store.apply(end_by_id(&session), 3).await.unwrap();
    let ended = answered(store.apply(update(&session, 1, 1, "x"), 4).await.unwrap());

    assert_eq!(
        other_generation,
        UpdateSessionTitleReply::AttachmentSuperseded {}
    );
    assert_eq!(missing, UpdateSessionTitleReply::NoSuchSession {});
    assert_eq!(ended, UpdateSessionTitleReply::SessionEnded {});
    assert_eq!(stored(&store).await, ("kept".to_owned(), 0));
}

/// A crash-recovery register of the same session leaves its title and number
/// as they are; only the register that writes the session names its title.
#[tokio::test]
async fn crash_recovery_leaves_the_stored_title_and_number() {
    let mut store = SessionStoreFixture::new().await;
    let session = register_titled(&mut store, "launched").await;
    assert_eq!(
        answered(
            store
                .apply(update(&session, 1, 1, "renamed"), 1)
                .await
                .unwrap()
        ),
        applied(1)
    );

    let mut recovery = register("agent-titled");
    recovery.mode = RegisterMode::CrashRecovery {};
    recovery.title = Some(title("from recovery"));
    store.apply(Operation::Register(recovery), 2).await.unwrap();

    assert_eq!(stored(&store).await, ("renamed".to_owned(), 1));
}
