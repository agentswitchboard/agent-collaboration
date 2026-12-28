//! UW-22. Keep the writer exclusive even if SQLite has rolled a transaction back
//! automatically and SQLx still reports an open transaction.
use crate::{SessionLogStoreError, schema};
use sqlx::{Connection, SqliteConnection};
use std::path::{Path, PathBuf};

pub(crate) struct WriterConnection {
    pub(crate) path: PathBuf,
    closed: bool,
    open: Option<SqliteConnection>,
    #[cfg(feature = "test-support")]
    page_limit: Option<u32>,
}

impl WriterConnection {
    pub(crate) async fn open(
        path: &Path,
        migrator: &sqlx::migrate::Migrator,
    ) -> Result<Self, SessionLogStoreError> {
        Ok(Self {
            path: path.to_owned(),
            closed: false,
            open: Some(schema::open_writer_connection(path, migrator).await?),
            #[cfg(feature = "test-support")]
            page_limit: None,
        })
    }

    /// Callers borrow the writer only between transactions. A dropped transaction
    /// can still have a rollback queued on SQLx's worker.
    pub(crate) async fn get(&mut self) -> Result<&mut SqliteConnection, SessionLogStoreError> {
        if self.closed {
            return Err(SessionLogStoreError::from_sqlx(sqlx::Error::PoolClosed));
        }
        if let Some(connection) = self.open.as_mut()
            && connection.is_in_transaction()
        {
            connection
                .ping()
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
            // If SQLite rolled back first, SQLx's queued rollback cannot clear its depth.
            if connection.is_in_transaction()
                && let Some(stale) = self.open.take()
            {
                stale
                    .close()
                    .await
                    .map_err(SessionLogStoreError::from_sqlx)?;
            }
        }
        if let Some(ref mut connection) = self.open {
            return Ok(connection);
        }
        let connection = schema::reconnect_writer(&self.path).await?;
        #[cfg(feature = "test-support")]
        let connection = {
            let mut connection = connection;
            if let Some(limit) = self.page_limit {
                set_page_limit(&mut connection, limit).await?;
            }
            connection
        };
        Ok(self.open.insert(connection))
    }

    #[cfg(feature = "test-support")]
    pub(crate) async fn cap_file_pages(
        &mut self,
        max_pages: u32,
    ) -> Result<(), SessionLogStoreError> {
        set_page_limit(self.get().await?, max_pages).await?;
        self.page_limit = Some(max_pages);
        Ok(())
    }

    pub(crate) async fn close(&mut self) -> Result<(), SessionLogStoreError> {
        self.closed = true;
        if let Some(connection) = self.open.take() {
            connection
                .close()
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
        }
        Ok(())
    }
}

#[cfg(feature = "test-support")]
async fn set_page_limit(
    connection: &mut SqliteConnection,
    max_pages: u32,
) -> Result<(), SessionLogStoreError> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "PRAGMA max_page_count = {max_pages}"
    )))
    .execute(connection)
    .await
    .map(|_| ())
    .map_err(SessionLogStoreError::from_sqlx)
}

#[cfg(test)]
#[path = "writer_connection_test.rs"]
mod tests;
