//! Normal Codex state is opened read-only; no alternate history database is created.
use crate::{StoredThreadQuery, stored_thread_page_query};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteRow},
};
use std::{path::Path, time::Duration};

const ACTIVE_THREAD_SQL: &str = "SELECT 1 FROM threads WHERE id = ? AND archived = 0 LIMIT 1";

pub struct StoredThreadCatalog {
    pool: SqlitePool,
}
impl StoredThreadCatalog {
    pub async fn open(codex_home: &Path) -> Result<Self, sqlx::Error> {
        Self::open_with_busy_timeout(codex_home, Duration::ZERO).await
    }

    /// Only custody waits briefly through contention. Session listings must fail fast.
    pub async fn open_for_recipient_lookup(codex_home: &Path) -> Result<Self, sqlx::Error> {
        Self::open_with_busy_timeout(codex_home, Duration::from_millis(250)).await
    }

    async fn open_with_busy_timeout(
        codex_home: &Path,
        busy_timeout: Duration,
    ) -> Result<Self, sqlx::Error> {
        let options = SqliteConnectOptions::new()
            .filename(codex_home.join("state_5.sqlite"))
            .read_only(true)
            .create_if_missing(false)
            .busy_timeout(busy_timeout)
            .pragma("query_only", "ON");
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        Ok(Self { pool })
    }

    pub async fn uses_router(&self, session_id: &str) -> Result<bool, sqlx::Error> {
        let provider: Option<String> = sqlx::query_scalar(
            "SELECT model_provider FROM threads WHERE id=? AND archived=0 LIMIT 1",
        )
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(provider.as_deref() == Some("codex-router")
            || (cfg!(debug_assertions) && provider.as_deref() == Some("codex-router-debug")))
    }

    pub async fn contains_active_thread(&self, session_id: &str) -> Result<bool, sqlx::Error> {
        let found: Option<i64> = sqlx::query_scalar(ACTIVE_THREAD_SQL)
            .bind(session_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(found.is_some())
    }

    pub async fn read_page(
        &self,
        query: &StoredThreadQuery,
    ) -> Result<Vec<SqliteRow>, sqlx::Error> {
        stored_thread_page_query(query)
            .build()
            .fetch_all(&self.pool)
            .await
    }
    pub async fn close(self) {
        self.pool.close().await;
    }
}

#[cfg(test)]
#[path = "stored_thread_catalog_test.rs"]
mod tests;
