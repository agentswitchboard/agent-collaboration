//! The Router's own session titles (R75): the newest title each session was renamed to, and
//! which title event Central's list last matched.

use sqlx::{Row, sqlite::SqliteRow};

use crate::{SessionLogKey, SessionLogStore, SessionLogStoreError, session_rows::stored_count};

/// The Router's own title for a session (R75), and which title event Central last matched.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredTitle {
    pub session_key: SessionLogKey,
    pub title: String,
    pub title_event_number: u64,
    pub central_published_event_number: Option<u64>,
}

impl StoredTitle {
    /// Whether Central's list still needs this title.
    #[must_use]
    pub fn needs_publish(&self) -> bool {
        self.central_published_event_number != Some(self.title_event_number)
    }
}

/// Reads one row of `session_key, title, title_event_number, central_published_event_number`.
fn stored_title(row: &SqliteRow) -> Result<StoredTitle, SessionLogStoreError> {
    Ok(StoredTitle {
        session_key: SessionLogKey::new(row.get::<String, _>(0)),
        title: row.get(1),
        title_event_number: stored_count(row.get(2), "title_event_number")?,
        central_published_event_number: row
            .get::<Option<i64>, _>(3)
            .map(|number| stored_count(number, "central_published_event_number"))
            .transpose()?,
    })
}

impl SessionLogStore {
    /// The Router's title for one session, if it has one. Reads that session's rows alone:
    /// the title producer asks this for every title a provider gives.
    pub async fn latest_title(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<Option<StoredTitle>, SessionLogStoreError> {
        sqlx::query(
            "SELECT headers.session_key, titles.title, titles.title_event_number, \
                    titles.central_published_event_number \
             FROM session_headers AS headers \
             JOIN session_titles AS titles ON titles.session_log_id = headers.session_log_id \
             WHERE headers.session_key = ?",
        )
        .bind(session_key.as_str())
        .fetch_optional(&mut self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?
        .as_ref()
        .map(stored_title)
        .transpose()
    }

    /// Every title Central's list does not yet match, for the retried publish (R75).
    pub async fn unpublished_titles(&mut self) -> Result<Vec<StoredTitle>, SessionLogStoreError> {
        let rows = sqlx::query(
            "SELECT headers.session_key, titles.title, titles.title_event_number, \
                    titles.central_published_event_number \
             FROM session_titles AS titles \
             JOIN session_headers AS headers ON headers.session_log_id = titles.session_log_id \
             ORDER BY titles.title_row_id",
        )
        .fetch_all(&mut self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        let titles = rows
            .iter()
            .map(stored_title)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(titles
            .into_iter()
            .filter(StoredTitle::needs_publish)
            .collect())
    }

    /// Records that Central's list matches the title event `title_event_number`.
    pub async fn mark_title_published(
        &mut self,
        session_key: &SessionLogKey,
        title_event_number: u64,
        at_ms: i64,
    ) -> Result<(), SessionLogStoreError> {
        sqlx::query(
            "UPDATE session_titles SET central_published_event_number = ?, updated_at = ? \
             WHERE session_log_id = (SELECT session_log_id FROM session_headers WHERE session_key = ?) \
               AND title_event_number = ?",
        )
        .bind(i64::try_from(title_event_number).unwrap_or(i64::MAX))
        .bind(at_ms)
        .bind(session_key.as_str())
        .bind(i64::try_from(title_event_number).unwrap_or(i64::MAX))
        .execute(&mut self.connection)
        .await
        .map(|_| ())
        .map_err(SessionLogStoreError::from_sqlx)
    }
}

#[cfg(test)]
#[path = "session_title_store_test.rs"]
mod tests;
