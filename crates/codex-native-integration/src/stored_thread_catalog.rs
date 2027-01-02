//! Normal Codex state is opened read-only; no alternate history database is created.
use crate::{StoredThreadQuery, stored_thread_page_query};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteRow},
};
use std::{path::Path, time::Duration};

const ACTIVE_THREAD_SQL: &str = "SELECT 1 FROM threads WHERE id = ? AND archived = 0 LIMIT 1";

const ARCHIVE_SQL: &str = "SELECT archived FROM threads WHERE id = ? LIMIT 1";

fn archive_flag(flag: i64) -> Result<bool, sqlx::Error> {
    match flag {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(sqlx::Error::Protocol("invalid Codex archived flag".into())),
    }
}

const RESUME_SQL: &str =
    "SELECT archived, approval_mode, sandbox_policy, cwd FROM threads WHERE id = ? LIMIT 1";

pub struct StoredThreadResumeRecord {
    pub archived: bool,
    pub approval_mode: String,
    pub sandbox_policy: String,
    pub cwd: Option<String>,
}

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

    pub async fn active_at(home: &Path, id: &str) -> Result<bool, &'static str> {
        if !tokio::fs::try_exists(home.join("state_5.sqlite"))
            .await
            .map_err(|_| "stored_catalog_exists_check_failed")?
        {
            return Ok(false);
        }
        let catalog = Self::open_for_recipient_lookup(home)
            .await
            .map_err(|_| "stored_catalog_open_failed")?;
        let result = catalog.contains_active_thread(id).await;
        catalog.close().await;
        result.map_err(|_| "stored_catalog_query_failed")
    }

    /// Missing catalogs have no archive evidence. An unreadable one must block a Codex load.
    pub async fn archived_at(home: &Path, id: &str) -> Result<Option<bool>, sqlx::Error> {
        if !tokio::fs::try_exists(home.join("state_5.sqlite")).await? {
            return Ok(None);
        }
        let catalog = Self::open_for_recipient_lookup(home).await?;
        let result = catalog.archived(id).await;
        catalog.close().await;
        result
    }

    async fn archived(&self, id: &str) -> Result<Option<bool>, sqlx::Error> {
        sqlx::query_scalar::<_, i64>(ARCHIVE_SQL)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .map(archive_flag)
            .transpose()
    }

    pub async fn resume_record(
        &self,
        session_id: &str,
    ) -> Result<Option<StoredThreadResumeRecord>, sqlx::Error> {
        let row = sqlx::query_as::<_, (i64, String, String, Option<String>)>(RESUME_SQL)
            .bind(session_id)
            .fetch_optional(&self.pool)
            .await?;
        row.map(|(flag, approval_mode, sandbox_policy, cwd)| {
            let archived = archive_flag(flag)?;
            Ok(StoredThreadResumeRecord {
                archived,
                approval_mode,
                sandbox_policy,
                cwd,
            })
        })
        .transpose()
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
