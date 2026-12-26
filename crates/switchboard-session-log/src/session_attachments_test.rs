use super::*;
use crate::session_log_test_support::{AT_MS, command_event, queued_command, store_with_session};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn sample(sender: PersonId, request_id: String) -> Upload {
    Upload {
        request_id,
        sender,
        media_type: "image/png".into(),
        name: "example.png".into(),
        raw_hash: vec![1; 64],
        body: vec![2; 12],
        encoded_len: 16,
        encoded_hash: "a".repeat(64).parse().unwrap(),
    }
}
#[tokio::test]
async fn a_second_unclaimable_file_rolls_back_the_entire_receipt() {
    let (_dir, mut store, key) = store_with_session("two files").await;
    let log = store.head(&key).await.unwrap().unwrap().session_log_id;
    let mut queued = queued_command(1);
    let CommandEvent::Queued { receipt, .. } = &mut queued else {
        panic!("queued")
    };
    let upload = sample(receipt.sender.clone(), store.ids().mint_text(AT_MS));
    let row = store
        .store_upload(&log, upload, AT_MS)
        .await
        .unwrap()
        .unwrap();
    let part = store
        .prompt_attachment(&key, &receipt.sender, &row.id, None, AT_MS)
        .await
        .unwrap()
        .unwrap()
        .part;
    let ReceiptAction::Prompt { prompt } = &mut receipt.action else {
        panic!("prompt")
    };
    prompt.parts.extend([part.clone(), part]);
    let id = store.ids().mint_text(AT_MS);
    let event = command_event(&store, &id, queued);
    let outcomes = store
        .commit_group(
            &[crate::SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![event],
            }],
            AT_MS,
        )
        .await
        .unwrap();
    assert!(matches!(
        outcomes.as_slice(),
        [crate::SessionLogMemberOutcome::EventsRefused(
            crate::SessionLogEventRefusal::NotClaimable
        )]
    ));
    assert_eq!(
        store.head(&key).await.unwrap().unwrap().newest_event_number,
        0
    );
    assert!(
        store
            .prompt_attachment(&key, &row.sender, &row.id, None, AT_MS)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn attachment_queries_seek_past_other_sessions() {
    let mut costs = Vec::new();
    for n in [100, 5000] {
        let (_dir, mut store, key) = store_with_session("cost").await;
        let log = store.head(&key).await.unwrap().unwrap().session_log_id;
        let db = store.connection.get().await.unwrap();
        sqlx::query("INSERT INTO session_headers(session_log_id,session_key,current_history_id,created_at,updated_at) VALUES('019abcde-f001-7a23-8b45-6789abcdef29','other','019abcde-f001-7a23-8b45-6789abcdef30',0,0)").execute(&mut *db).await.unwrap();
        sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
        INSERT INTO session_attachments SELECT printf('019abcde-f001-7a23-8b45-%012x',i),'019abcde-f001-7a23-8b45-6789abcdef29',printf('019abcde-f001-7a23-8b46-%012x',i),'019abcde-f001-7a23-8b45-6789abcdef31','image/png','a',8,zeroblob(64),12,hex(zeroblob(32)),zeroblob(8),NULL,?,0,0 FROM ids").bind(n).bind(AT_MS+LIFETIME_MS).execute(&mut *db).await.unwrap();
        for query in [
            "DELETE FROM session_attachments WHERE expires_at_ms <= ? AND claimed_by_request_id IS NULL",
            "SELECT attachment_id,sender_person_id,encoded_len,encoded_sha256,raw_bytes,COALESCE(expires_at_ms,created_at+?) AS expiry FROM session_attachments WHERE session_log_id=? AND upload_request_id=?",
            "SELECT COALESCE(SUM(raw_bytes),0) FROM session_attachments WHERE session_log_id=?",
            "INSERT INTO session_attachments(attachment_id,session_log_id,upload_request_id,sender_person_id,media_type,name,raw_bytes,raw_sha512,encoded_len,encoded_sha256,body,expires_at_ms,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            "SELECT media_type,name,raw_bytes,raw_sha512,body FROM session_attachments WHERE attachment_id=? AND session_log_id=(SELECT session_log_id FROM session_headers WHERE session_key=?) AND sender_person_id=? AND claimed_by_request_id IS ? AND (claimed_by_request_id IS NOT NULL OR expires_at_ms>?)",
            "UPDATE session_attachments SET claimed_by_request_id=?,expires_at_ms=NULL,updated_at=? WHERE attachment_id=? AND session_log_id=? AND sender_person_id=? AND claimed_by_request_id IS NULL AND expires_at_ms>? AND media_type=? AND name=? AND raw_bytes=?",
            "UPDATE session_attachments SET claimed_by_request_id=NULL,expires_at_ms=?,updated_at=? WHERE session_log_id=? AND claimed_by_request_id=?",
            "DELETE FROM session_attachments WHERE session_log_id=? AND claimed_by_request_id=?",
            "DELETE FROM session_attachments WHERE session_log_id=(SELECT session_log_id FROM session_headers WHERE session_key=?) AND claimed_by_request_id IS NOT NULL",
        ] {
            let plan = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {query}")))
                .fetch_all(&mut *db)
                .await
                .unwrap();
            let details = plan
                .iter()
                .map(|row| row.get::<String, _>(3))
                .collect::<Vec<_>>();
            eprintln!("attachment plan {query}: {details:?}");
            assert!(
                details
                    .iter()
                    .all(|row| !row.contains("SCAN ") && !row.contains("TEMP B-TREE"))
            );
        }
        let steps = Arc::new(AtomicUsize::new(0));
        let counter = steps.clone();
        db.lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        let mut queued = queued_command(1);
        let CommandEvent::Queued { receipt, .. } = &mut queued else {
            panic!("queued")
        };
        let request = store.ids().mint_text(AT_MS);
        let sender = receipt.sender.clone();
        assert!(
            store
                .prior_upload(&log, &request, AT_MS)
                .await
                .unwrap()
                .is_none()
        );
        let upload = sample(sender.clone(), request.clone());
        let row = store
            .store_upload(&log, upload, AT_MS)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .prior_upload(&log, &request, AT_MS)
                .await
                .unwrap()
                .unwrap()
                .id,
            row.id
        );
        let file = store
            .prompt_attachment(&key, &sender, &row.id, None, AT_MS)
            .await
            .unwrap()
            .unwrap();
        let ReceiptAction::Prompt { prompt } = &mut receipt.action else {
            panic!("prompt")
        };
        prompt.parts.push(file.part);
        let id = store.ids().mint_text(AT_MS);
        let event = command_event(&store, &id, queued);
        store
            .commit_group(
                &[crate::SessionLogGroupMember::Events {
                    session_key: key.clone(),
                    events: vec![event],
                }],
                AT_MS,
            )
            .await
            .unwrap();
        assert!(
            store
                .prompt_attachment(&key, &sender, &row.id, Some(&id), AT_MS)
                .await
                .unwrap()
                .is_some()
        );
        store.release_ended_files(&key).await.unwrap();
        assert!(
            store
                .prompt_attachment(&key, &sender, &row.id, Some(&id), AT_MS)
                .await
                .unwrap()
                .is_none()
        );
        store
            .connection
            .get()
            .await
            .unwrap()
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        costs.push(steps.load(Ordering::Relaxed));
    }
    eprintln!("attachment work 100/5000 {costs:?}");
    let [small, large] = costs.as_slice() else {
        panic!("two histories")
    };
    assert!(*small > 0 && *large > 0 && *large < 2 * small);
}
