//! UW-22. Keep the writer exclusive even if SQLite has rolled a group back
//! automatically and SQLx still reports an open transaction.
use crate::{SessionLogStoreError, schema};
use sqlx::{Connection, SqliteConnection};
use std::path::{Path, PathBuf};

pub(crate) struct WriterConnection {
    path: PathBuf,
    open: Option<SqliteConnection>,
    #[cfg(feature = "test-support")]
    page_limit: Option<u32>,
}

impl WriterConnection {
    pub(crate) async fn open(path: &Path) -> Result<Self, SessionLogStoreError> {
        Ok(Self {
            path: path.to_owned(),
            open: Some(schema::open_writer_connection(path).await?),
            #[cfg(feature = "test-support")]
            page_limit: None,
        })
    }

    /// Only an automatic rollback on a full disk can put the store into
    /// reconnect mode. Never create a missing file or run migrations here.
    pub(crate) async fn get(&mut self) -> Result<&mut SqliteConnection, SessionLogStoreError> {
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

    /// Synchronize with the rollback queued by Transaction::drop. A normal
    /// rollback has cleared SQLx's depth by the time the ping returns.
    pub(crate) async fn after_full(&mut self) -> Result<(), SessionLogStoreError> {
        let Some(connection) = self.open.as_mut() else {
            return Ok(());
        };
        connection
            .ping()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        if connection.is_in_transaction()
            && let Some(stale) = self.open.take()
        {
            stale
                .close()
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
            self.get().await?;
        }
        Ok(())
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

    #[cfg(feature = "test-support")]
    pub(crate) async fn close(self) -> Result<(), SessionLogStoreError> {
        if let Some(connection) = self.open {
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
