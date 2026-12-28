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
async fn a_bad_attachment_description_reports_the_field_and_leaves_other_files_readable() {
    let (_dir, mut store, key) = store_with_session("descriptions").await;
    let log = store.head(&key).await.unwrap().unwrap().session_log_id;
    let CommandEvent::Queued { receipt, .. } = queued_command(1) else {
        panic!("queued")
    };
    let sender = receipt.sender;
    let mut valid = sample(sender.clone(), store.ids().mint_text(AT_MS));
    valid.name = "é".repeat(100);
    let good = store
        .store_upload(&log, valid, AT_MS)
        .await
        .unwrap()
        .unwrap();
    let upload = sample(sender.clone(), store.ids().mint_text(AT_MS));
    let bad = store
        .store_upload(&log, upload, AT_MS)
        .await
        .unwrap()
        .unwrap();
    let too_long = "é".repeat(101);
    for (name, media, field) in [
        ("", "image/png", "name"),
        (".", "image/png", "name"),
        ("..", "image/png", "name"),
        ("a/b", "image/png", "name"),
        ("a\\b", "image/png", "name"),
        ("a\nb", "image/png", "name"),
        (too_long.as_str(), "image/png", "name"),
        ("ok.png", "image/svg+xml", "media_type"),
        ("ok.png", "", "media_type"),
    ] {
        sqlx::query("UPDATE session_attachments SET name=?, media_type=? WHERE attachment_id=?")
            .bind(name)
            .bind(media)
            .bind(bad.id.as_str())
            .execute(store.connection.get().await.unwrap())
            .await
            .unwrap();
        let result = store
            .prompt_attachment(&key, &sender, &bad.id, None, AT_MS)
            .await;
        assert!(matches!(result, Err(Error::InvalidRow(reason)) if reason == field));
        let other = store
            .prompt_attachment(&key, &sender, &good.id, None, AT_MS)
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(other.part, AdmittedPart::Attachment { name, media_type, .. }
            if name == "é".repeat(100) && media_type == "image/png")
        );
    }
}

#[tokio::test]
async fn attachment_queries_seek_past_other_sessions() {
    let mut costs = Vec::new();
    for n in [100, 5000] {
        let (_dir, mut store, key) = store_with_session("cost").await;
        let log = store.head(&key).await.unwrap().unwrap().session_log_id;
        let orphan = store.ids().mint_text(AT_MS);
        let CommandEvent::Queued { mut receipt, .. } = queued_command(1) else {
            panic!("queue receipt")
        };
        let ReceiptAction::Prompt { prompt } = &mut receipt.action else {
            panic!("prompt")
        };
        prompt.verb = crate::PromptVerb::Start { auto: true };
        let events = vec![
            command_event(&store, &orphan, CommandEvent::Received { receipt }),
            command_event(
                &store,
                &orphan,
                CommandEvent::Claimed {
                    turn_id: None,
                    admission_id: store.ids().mint_text(AT_MS),
                },
            ),
        ];
        crate::session_log_test_support::save_commands(&mut store, &key, events).await;
        let db = store.connection.get().await.unwrap();
        sqlx::query("INSERT INTO session_headers(session_log_id,session_key,current_history_id,created_at,updated_at) VALUES('019abcde-f001-7a23-8b45-6789abcdef29','other','019abcde-f001-7a23-8b45-6789abcdef30',0,0)").execute(&mut *db).await.unwrap();
        sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
        INSERT INTO session_attachments SELECT printf('019abcde-f001-7a23-8b45-%012x',i),'019abcde-f001-7a23-8b45-6789abcdef29',printf('019abcde-f001-7a23-8b46-%012x',i),'019abcde-f001-7a23-8b45-6789abcdef31','image/png','a',8,zeroblob(64),12,hex(zeroblob(32)),zeroblob(8),NULL,?,0,0 FROM ids").bind(n).bind(AT_MS+LIFETIME_MS).execute(&mut *db).await.unwrap();
        for query in [
            PRUNE_EXPIRED,
            AT_CAPACITY,
            RELEASE_CLAIM,
            crate::restart_recovery::RECOVER_CLAIMS_SQL,
            "SELECT attachment_id,sender_person_id,encoded_len,encoded_sha256,raw_bytes,expires_at_ms IS NULL AS claimed,COALESCE(expires_at_ms,created_at+?) AS expiry FROM session_attachments WHERE session_log_id=? AND upload_request_id=?",
            "SELECT COALESCE(SUM(raw_bytes),0) FROM session_attachments WHERE session_log_id=?",
            "INSERT INTO session_attachments(attachment_id,session_log_id,upload_request_id,sender_person_id,media_type,name,raw_bytes,raw_sha512,encoded_len,encoded_sha256,body,expires_at_ms,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            "SELECT media_type,name,raw_bytes,raw_sha512,body FROM session_attachments WHERE attachment_id=? AND session_log_id=(SELECT session_log_id FROM session_headers WHERE session_key=?) AND sender_person_id=? AND claimed_by_request_id IS ? AND (claimed_by_request_id IS NOT NULL OR expires_at_ms>?)",
            "UPDATE session_attachments SET claimed_by_request_id=?,expires_at_ms=NULL,updated_at=? WHERE attachment_id=? AND session_log_id=? AND sender_person_id=? AND claimed_by_request_id IS NULL AND expires_at_ms>? AND media_type=? AND name=? AND raw_bytes=?",
            "UPDATE session_attachments SET claimed_by_request_id=NULL,expires_at_ms=?,updated_at=? WHERE session_log_id=? AND claimed_by_request_id=?",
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
        let db = store.connection.get().await.unwrap();
        let before_recovery = steps.load(Ordering::Relaxed);
        let claims =
            sqlx::query_as::<_, (String, String)>(crate::restart_recovery::RECOVER_CLAIMS_SQL)
                .fetch_all(&mut *db)
                .await
                .unwrap();
        let recovery = steps.load(Ordering::Relaxed) - before_recovery;
        assert_eq!(claims, vec![(log.clone(), orphan)]);
        assert!(recovery > 0);
        eprintln!("unrelated files {n}, recovery steps {recovery}");
        let pull = CommandEvent::EntryChanged {
            target_request_id: id.parse().unwrap(),
            change: WaitingEntryChange::PulledBack,
        };
        project_command(db, &log, &id, &pull, AT_MS).await.unwrap();
        let file = store
            .prompt_attachment(&key, &sender, &row.id, None, AT_MS)
            .await
            .unwrap()
            .unwrap();
        for placed in [false, true] {
            let mut next = queued_command(2);
            let CommandEvent::Queued { receipt, .. } = &mut next else {
                panic!("queue")
            };
            let ReceiptAction::Prompt { prompt } = &mut receipt.action else {
                panic!("prompt")
            };
            let mut part = file.part.clone();
            if placed {
                let upload = sample(sender.clone(), store.ids().mint_text(AT_MS));
                let second = store
                    .store_upload(&log, upload, AT_MS)
                    .await
                    .unwrap()
                    .unwrap();
                let AdmittedPart::Attachment { attachment_id, .. } = &mut part else {
                    panic!("file")
                };
                *attachment_id = second.id;
            }
            prompt.parts.push(part);
            let db = store.connection.get().await.unwrap();
            assert!(claim_files(db, &log, &id, &next, AT_MS).await.unwrap());
            let event = if placed {
                CommandEvent::Placed {
                    turn_id: "turn".parse().unwrap(),
                    item_id: "item".parse().unwrap(),
                }
            } else {
                CommandEvent::EntryChanged {
                    target_request_id: id.parse().unwrap(),
                    change: WaitingEntryChange::Cancelled,
                }
            };
            project_command(db, &log, &id, &event, AT_MS).await.unwrap();
            let remaining: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM session_attachments WHERE session_log_id=?",
            )
            .bind(&log)
            .fetch_one(db)
            .await
            .unwrap();
            assert_eq!(remaining, 0);
        }
        store.release_immediate_files(&key, &id).await.unwrap();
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

#[tokio::test]
async fn upload_cost_is_bounded_at_capacity_and_with_expired_backlog() {
    let mut samples = Vec::new();
    for backlog in [100_i64, 5000] {
        let (_dir, mut store, key) = store_with_session("full").await;
        let log = store.head(&key).await.unwrap().unwrap().session_log_id;
        let db = store.connection.get().await.unwrap();
        sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<255)
          INSERT INTO session_attachments SELECT printf('019abcde-f001-7a23-8b45-%012x',i),?,printf('019abcde-f001-7a23-8b46-%012x',i),'019abcde-f001-7a23-8b45-6789abcdef31','image/png','a',8,zeroblob(64),12,hex(zeroblob(32)),zeroblob(8),CASE WHEN i=1 THEN 'claimed' END,CASE WHEN i>1 THEN ? END,0,0 FROM ids").bind(&log).bind(AT_MS+LIFETIME_MS).execute(&mut *db).await.unwrap();
        sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<20)
        INSERT INTO session_headers(session_log_id,session_key,current_history_id,created_at,updated_at) SELECT printf('019abcde-f001-7a23-8b47-%012x',i),'expired-'||i,printf('019abcde-f001-7a23-8b48-%012x',i),0,0 FROM ids").execute(&mut *db).await.unwrap();
        sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
          INSERT INTO session_attachments SELECT printf('019abcde-f001-7a23-8b49-%012x',i),printf('019abcde-f001-7a23-8b47-%012x',1+(i-1)/250),printf('019abcde-f001-7a23-8b46-%012x',i),'019abcde-f001-7a23-8b45-6789abcdef31','image/png','a',8,zeroblob(64),12,hex(zeroblob(32)),zeroblob(8),NULL,i,0,0 FROM ids").bind(backlog).execute(&mut *db).await.unwrap();
        let counter = Arc::new(AtomicUsize::new(0));
        let steps = counter.clone();
        db.lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                steps.fetch_add(1, Ordering::Relaxed);
                true
            });
        let request = store.ids().mint_text(AT_MS);
        let sender: PersonId = "019abcde-f001-7a23-8b45-6789abcdef31".parse().unwrap();
        assert!(
            store
                .prior_upload(&log, &request, AT_MS)
                .await
                .unwrap()
                .is_none()
        );
        let prune = counter.swap(0, Ordering::Relaxed);
        assert!(
            store
                .store_upload(&log, sample(sender.clone(), request), AT_MS)
                .await
                .unwrap()
                .is_some()
        );
        let insert = counter.swap(0, Ordering::Relaxed);
        let request = store.ids().mint_text(AT_MS);
        assert!(
            store
                .store_upload(&log, sample(sender, request), AT_MS)
                .await
                .unwrap()
                .is_none()
        );
        let db = store.connection.get().await.unwrap();
        db.lock_handle().await.unwrap().remove_progress_handler();
        let reject = counter.load(Ordering::Relaxed);
        let (left, oldest): (i64, i64) = sqlx::query_as(
            "SELECT count(*), min(expires_at_ms) FROM session_attachments WHERE expires_at_ms<=?",
        )
        .bind(AT_MS)
        .fetch_one(&mut *db)
        .await
        .unwrap();
        assert_eq!((left, oldest), (backlog - 64, 65));
        let mut batches = vec![];
        loop {
            let n = sweep_expired(db, AT_MS).await.unwrap();
            assert!(n <= 64);
            batches.push(n);
            if n < 64 {
                break;
            }
        }
        assert_eq!(batches.iter().sum::<u64>(), u64::try_from(left).unwrap());
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM session_attachments")
                .fetch_one(db)
                .await
                .unwrap(),
            256
        );
        samples.push([prune, insert, reject]);
    }
    eprintln!("100/5000 expired [prune+miss, 256th, refused 257th] {samples:?}");
    let [small, large] = samples.as_slice() else {
        panic!("sizes")
    };
    for (a, b) in small.iter().zip(large) {
        assert!(*a > 0 && *b > 0 && *b < 2 * a);
    }
}
