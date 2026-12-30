//! The table stays at its enforced maximum, and no call costs more when the Mac has admitted more
//! chats. Prints the raw query plans and the work of each call for the receipt.
use super::{
    MOST_REX_PANES,
    tests::{chat, pane},
};
use crate::{CREDENTIALS_DATABASE, CredentialsStore, StoredCredentialState};
use sqlx::Row as _;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const STATEMENTS: [(&str, &str); 7] = [
    (
        "save_rex_pane_binding",
        include_str!("queries/save_rex_pane_binding.sql"),
    ),
    (
        "remove_other_chat_in_rex_pane",
        include_str!("queries/remove_other_chat_in_rex_pane.sql"),
    ),
    (
        "remove_oldest_rex_panes",
        include_str!("queries/remove_oldest_rex_panes.sql"),
    ),
    (
        "remove_rex_pane_binding",
        include_str!("queries/remove_rex_pane_binding.sql"),
    ),
    (
        "remove_rex_pane_of_chat",
        include_str!("queries/remove_rex_pane_of_chat.sql"),
    ),
    (
        "rex_pane_binding_is_saved",
        include_str!("queries/rex_pane_binding_is_saved.sql"),
    ),
    (
        "rex_pane_bindings",
        include_str!("queries/rex_pane_bindings.sql"),
    ),
];

/// `chats` admitted chats, of which as many as the table takes have a pane.
async fn filled(root: &std::path::Path, chats: u32) -> CredentialsStore {
    let mut store = CredentialsStore::open(&root.join(CREDENTIALS_DATABASE))
        .await
        .unwrap();
    for number in [1, 2] {
        store
            .save_session_credential(&chat(number), 1)
            .await
            .unwrap();
    }
    sqlx::query(
        "WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i < ?)
         INSERT INTO session_credentials (central_session_id, machine_id, organization_id,
             enrollment_id, workspace_id, agent_program, endpoint_service_id, endpoint_id,
             agent_session_id, secret_sealed, created_at, updated_at)
         SELECT printf('019abcde-f001-7a23-8b44-%012x', i), machine_id, organization_id,
             enrollment_id, workspace_id, agent_program, endpoint_service_id, endpoint_id,
             'filled-' || i, secret_sealed, 1, 1
         FROM ids CROSS JOIN session_credentials WHERE agent_session_id = 'chat-1'",
    )
    .bind(chats)
    .execute(store.connection_mut().await.unwrap())
    .await
    .unwrap();
    // The table is full at both sizes. Its rows need no chat each: only the work is measured.
    sqlx::raw_sql("PRAGMA foreign_keys = OFF")
        .execute(store.connection_mut().await.unwrap())
        .await
        .unwrap();
    sqlx::query(
        "WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i < ?)
         INSERT INTO rex_pane_bindings (binding_id, agent_session_id, machine_id, agent_program,
             rex_server, rex_block_id, rex_session_id, rex_instance_id, program_pid,
             program_started_at_ms, program_name, created_at, updated_at)
         SELECT printf('019abcde-f001-7a23-8b47-%012x', i), 'filled-' || i, machine_id, 'claude',
             'unix:///tmp/work/s', 'block:' || i, 'session:1',
             '019f0000-0000-4000-8000-000000000102', 40, 1, 'claude', i, i
         FROM ids CROSS JOIN session_credentials WHERE agent_session_id = 'chat-1'",
    )
    .bind(MOST_REX_PANES)
    .execute(store.connection_mut().await.unwrap())
    .await
    .unwrap();
    sqlx::raw_sql("PRAGMA foreign_keys = ON")
        .execute(store.connection_mut().await.unwrap())
        .await
        .unwrap();
    store
}

async fn measure(chats: u32, plans: bool) -> Vec<(&'static str, usize)> {
    let root = tempfile::tempdir().unwrap();
    let mut store = filled(root.path(), chats).await;
    if plans {
        for (name, statement) in STATEMENTS {
            let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
                "EXPLAIN QUERY PLAN {statement}"
            )))
            .fetch_all(store.connection_mut().await.unwrap())
            .await
            .unwrap();
            for line in plan {
                let line: String = line.get("detail");
                eprintln!("plan {name}: {line}");
                let bounded = matches!(name, "rex_pane_bindings" | "remove_oldest_rex_panes");
                assert!(bounded || !line.starts_with("SCAN "), "{name}: {line}");
                assert!(!line.contains("TEMP B-TREE"), "{name}: {line}");
            }
        }
    }
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    store
        .connection_mut()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let mut work = Vec::new();
    let mut done = |name| work.push((name, steps.swap(0, Ordering::Relaxed)));
    let newest = i64::from(MOST_REX_PANES) + 1;
    let first = pane(1, 1, newest);
    store.save_rex_pane(&first).await.unwrap();
    done("save into the full table");
    let read = store.rex_panes().await.unwrap();
    done("read at the start");
    assert_eq!(read.panes.len() + read.unreadable, MOST_REX_PANES as usize);
    // The row that was updated longest ago made room, and no other.
    let mut ages = read.panes.iter().map(|pane| pane.bound_at_ms);
    assert!(!ages.any(|age| age == 1) && read.panes.contains(&first));
    let mut same_pane = pane(2, 2, newest + 1);
    same_pane.rex_block_id = first.rex_block_id.clone();
    store.save_rex_pane(&same_pane).await.unwrap();
    done("save another chat into the pane");
    assert!(store.is_rex_pane_saved(same_pane.binding_id).await.unwrap());
    done("is it saved");
    assert!(!store.is_rex_pane_saved(first.binding_id).await.unwrap());
    done("is it saved, a miss");
    assert!(!store.remove_rex_pane(first.binding_id).await.unwrap());
    done("remove, a miss");
    let closed = StoredCredentialState::Closed { closed_at_ms: 5 };
    let target = chat(2);
    let target = target.central_session_id();
    assert!(
        store
            .set_session_desired_state(target, 1, closed, 5)
            .await
            .unwrap()
    );
    done("close the chat");
    assert!(!store.is_rex_pane_saved(same_pane.binding_id).await.unwrap());
    done("is it saved, after closing");
    assert!(
        store
            .remove_rex_pane(read.panes[1].binding_id)
            .await
            .unwrap()
    );
    done("remove");
    store
        .connection_mut()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    work
}

#[tokio::test]
async fn no_call_costs_more_with_more_chats_and_the_table_stays_at_its_maximum() {
    let (small, large) = (measure(100, true).await, measure(5000, false).await);
    for ((name, before), (_, after)) in small.into_iter().zip(large) {
        eprintln!("work {name}: 100 chats {before}, 5000 chats {after}");
        assert!(before > 0 && after > 0 && after < 2 * before, "{name}");
    }
}

#[tokio::test]
async fn a_clock_that_went_back_does_not_remove_the_row_just_saved() {
    let root = tempfile::tempdir().unwrap();
    let mut store = filled(root.path(), 3).await;
    let old = pane(1, 1, 0);
    store.save_rex_pane(&old).await.unwrap();
    assert!(store.is_rex_pane_saved(old.binding_id).await.unwrap());
    let read = store.rex_panes().await.unwrap();
    assert_eq!(read.panes.len() + read.unreadable, MOST_REX_PANES as usize);
}
