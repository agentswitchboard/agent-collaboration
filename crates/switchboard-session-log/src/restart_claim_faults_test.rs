//! A claimed prompt that may have been sent comes back held for a person. One whose own rows
//! cannot be read stays as it is stored, is named, and does not keep the others from coming back.
use super::{BAD, FIRST, GOOD_AFTER, NEIGHBOUR, add_session, damage, named, stored_rows};
use crate::{
    CommandEvent, PLAIN_JSON_ENCODING, SessionLogKey, SessionLogStore,
    session_log_test_support::{AT_MS, command_event, opened_store, queued_command, save_commands},
};
use switchboard_session_payloads::WaitingReason;

/// One prompt in `BAD` and one in `GOOD_AFTER`, each queued by event 1 and claimed by event 2.
async fn with_claimed_prompts() -> (tempfile::TempDir, SessionLogStore) {
    let (folder, mut store) = opened_store().await;
    for (name, request) in [(BAD, FIRST), (GOOD_AFTER, NEIGHBOUR)] {
        let key = add_session(&mut store, name).await;
        let claimed = CommandEvent::Claimed {
            turn_id: None,
            admission_id: "lost with the Router".to_owned(),
        };
        let events = vec![
            command_event(&store, request, queued_command(1)),
            command_event(&store, request, claimed),
        ];
        save_commands(&mut store, &key, events).await;
    }
    (folder, store)
}

async fn held(store: &mut SessionLogStore, session: &str) -> Vec<(String, Option<WaitingReason>)> {
    store
        .waiting_prompts(&SessionLogKey::new(session))
        .await
        .expect("waiting prompts")
        .entries
        .into_iter()
        .map(|entry| (entry.request_id.as_str().to_owned(), entry.hold_reason))
        .collect()
}

#[tokio::test]
async fn an_unreadable_claim_is_named_and_the_other_claims_still_come_back() {
    for (statement, reason) in [
        (
            "UPDATE session_events SET encoding = 'later' WHERE history_id = $H AND event_number = 1",
            "decode",
        ),
        (
            "UPDATE session_events SET body = X'ff' WHERE history_id = $H AND event_number = 1",
            "column type",
        ),
        (
            "DELETE FROM session_events WHERE history_id = $H AND event_number = 1",
            "opening receipt",
        ),
        (
            "UPDATE session_command_receipts SET request_id = X'ff' WHERE session_log_id = $S",
            "column type",
        ),
        (
            "UPDATE session_histories SET newest_event_number = X'ff' WHERE history_id = $H",
            "column type",
        ),
    ] {
        let (_folder, mut store) = with_claimed_prompts().await;
        damage(&mut store, BAD, statement).await;
        let before = stored_rows(&mut store).await;

        let first = store.repair_open_work(AT_MS + 1).await.expect("start");
        let after = stored_rows(&mut store).await;
        let second = store.repair_open_work(AT_MS + 2).await.expect("next start");

        assert_eq!(
            named(&first),
            [(Some(BAD), "session_command_receipts", reason)],
            "{statement}"
        );
        assert_eq!(first.unreadable_claims, 1, "{statement}");
        assert_eq!(
            held(&mut store, GOOD_AFTER).await,
            [(NEIGHBOUR.to_owned(), Some(WaitingReason::MayHaveBeenSent))],
            "{statement}"
        );
        let row_id = &first.unreadable.first().expect("one row").row_id;
        let kept = |rows: &[String]| {
            rows.iter()
                .find(|row| row.starts_with(&format!("session_command_receipts:'{row_id}'")))
                .cloned()
        };
        assert!(kept(&before).is_some(), "{statement}");
        assert_eq!(kept(&before), kept(&after), "{statement}");
        // The next start says so again and writes nothing.
        assert_eq!(second.unreadable, first.unreadable, "{statement}");
        assert_eq!(stored_rows(&mut store).await, after, "{statement}");
    }
}

/// Oracle: nothing is given up. Once the claim can be read, the next start puts it back.
#[tokio::test]
async fn a_claim_that_can_be_read_again_comes_back_on_the_next_start() {
    let (_folder, mut store) = with_claimed_prompts().await;
    let set_encoding = |encoding: &str| {
        format!(
            "UPDATE session_events SET encoding = '{encoding}' \
             WHERE history_id = $H AND event_number = 1"
        )
    };
    damage(&mut store, BAD, &set_encoding("later")).await;

    let first = store.repair_open_work(AT_MS + 1).await.expect("start");
    let missing = held(&mut store, BAD).await;
    damage(&mut store, BAD, &set_encoding(PLAIN_JSON_ENCODING)).await;
    let second = store.repair_open_work(AT_MS + 2).await.expect("next start");

    assert_eq!((first.unreadable_claims, missing), (1, Vec::new()));
    assert_eq!((second.unreadable_claims, second.unreadable.len()), (0, 0));
    assert_eq!(
        held(&mut store, BAD).await,
        [(FIRST.to_owned(), Some(WaitingReason::MayHaveBeenSent))]
    );
}
