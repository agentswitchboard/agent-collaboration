//! Raw inbox columns for seeding and inspecting disposable test databases.

use crate::{InboxStore, InboxStoreError, sqlite_steps};
use sqlx::{Connection, Row, Sqlite, Transaction};

#[derive(Clone, Debug, PartialEq)]
pub struct StoredRow {
    pub id: String,
    pub message: Option<String>,
    pub state: String,
    pub created: i64,
    pub updated: i64,
    pub expiry: Option<i64>,
}

pub struct InboxSeed<'store>(Transaction<'store, Sqlite>);

impl<'store> InboxSeed<'store> {
    pub async fn begin(store: &'store mut InboxStore) -> Result<Self, InboxStoreError> {
        Ok(Self(store.test_connection().await?.begin().await?))
    }

    pub async fn insert(&mut self, row: &StoredRow) -> Result<(), InboxStoreError> {
        sqlx::query(
            "INSERT INTO inbox_messages
            (message_id,message_json,delivery_state_json,created_at,updated_at,expires_at)
            VALUES (?,?,?,?,?,?)",
        )
        .bind(&row.id)
        .bind(&row.message)
        .bind(&row.state)
        .bind(row.created)
        .bind(row.updated)
        .bind(row.expiry)
        .execute(&mut *self.0)
        .await?;
        Ok(())
    }

    pub async fn repeat(
        &mut self,
        row: &StoredRow,
        first: u32,
        count: u32,
    ) -> Result<(), InboxStoreError> {
        if count == 0 {
            return Ok(());
        }
        let inserted = sqlx::query(
            "WITH RECURSIVE ids(n) AS (VALUES(?) UNION ALL SELECT n+1 FROM ids WHERE n < ?),
              samples AS (SELECT printf('019f0000-0000-7000-8000-%012x', n) AS id FROM ids)
             INSERT INTO inbox_messages
                (message_id,message_json,delivery_state_json,created_at,updated_at,expires_at)
             SELECT id, json_set(?, '$.messageId', id), ?, ?, ?, ? FROM samples",
        )
        .bind(i64::from(first))
        .bind(i64::from(first) + i64::from(count) - 1)
        .bind(&row.message)
        .bind(&row.state)
        .bind(row.created)
        .bind(row.updated)
        .bind(row.expiry)
        .execute(&mut *self.0)
        .await?;
        assert_eq!(inserted.rows_affected(), u64::from(count));
        Ok(())
    }

    pub async fn commit(self) -> Result<(), InboxStoreError> {
        self.0.commit().await?;
        Ok(())
    }
}

pub async fn snapshot(store: &mut InboxStore) -> Result<Vec<StoredRow>, InboxStoreError> {
    sqlx::query("SELECT * FROM inbox_messages ORDER BY message_id")
        .fetch_all(store.test_connection().await?)
        .await?
        .into_iter()
        .map(|row| {
            Ok(StoredRow {
                id: row.try_get("message_id")?,
                message: row.try_get("message_json")?,
                state: row.try_get("delivery_state_json")?,
                created: row.try_get("created_at")?,
                updated: row.try_get("updated_at")?,
                expiry: row.try_get("expires_at")?,
            })
        })
        .collect()
}

pub async fn damage_state(store: &mut InboxStore, id: &str) -> Result<u64, InboxStoreError> {
    Ok(
        sqlx::query("UPDATE inbox_messages SET delivery_state_json='{' WHERE message_id=?")
            .bind(id)
            .execute(store.test_connection().await?)
            .await?
            .rows_affected(),
    )
}

pub async fn delete_row(store: &mut InboxStore, id: &str) -> Result<u64, InboxStoreError> {
    Ok(sqlx::query("DELETE FROM inbox_messages WHERE message_id=?")
        .bind(id)
        .execute(store.test_connection().await?)
        .await?
        .rows_affected())
}

/// Include committed WAL contents in the independent copy.
pub async fn copy_database(
    store: &mut InboxStore,
    destination: &str,
) -> Result<(), InboxStoreError> {
    sqlx::query("VACUUM INTO ?")
        .bind(destination)
        .execute(store.test_connection().await?)
        .await?;
    Ok(())
}

pub async fn count_steps<Output>(
    store: &mut InboxStore,
    call: impl AsyncFnOnce(&mut InboxStore) -> Output,
) -> Result<(Output, usize), InboxStoreError> {
    Ok(sqlite_steps::count_sqlite_steps(store, InboxStore::test_connection, call).await?)
}
