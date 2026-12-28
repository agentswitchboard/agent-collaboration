//! The Router's own session titles (R75): the newest title each session was renamed to, and
//! which title event Central's list last matched.

use sqlx::{Row, sqlite::SqliteRow};

use crate::{SessionLogKey, SessionLogStore, SessionLogStoreError, session_rows::stored_count};

/// The most UTF-8 bytes one title may carry, as Central's list takes it (R57, R75).
pub const SESSION_TITLE_MAX_BYTES: usize = 1024;

/// Refuses a title Central's list could never take: a title is 1 to
/// [`SESSION_TITLE_MAX_BYTES`] UTF-8 bytes without NUL. The rule is
/// `fleet_identity_protocol::SessionTitle`'s, which this layer may not depend on; the Host's
/// tests hold the two together.
pub fn validate_session_title(title: &str) -> Result<(), SessionLogStoreError> {
    if title.is_empty() || title.len() > SESSION_TITLE_MAX_BYTES || title.contains('\0') {
        return Err(SessionLogStoreError::InvalidRow("title"));
    }
    Ok(())
}

/// The Router's own title for a session (R75), and which title event Central last matched.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredTitle {
    pub session_key: SessionLogKey,
    pub title: String,
    pub title_event_number: u64,
    pub central_published_event_number: Option<u64>,
}

impl StoredTitle {
    /// Older Routers saved local renames that Central can never accept.
    /// Keep those names locally without retrying them on every pass.
    #[must_use]
    pub fn needs_publish(&self) -> bool {
        self.central_published_event_number != Some(self.title_event_number)
            && validate_session_title(&self.title).is_ok()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SkippedTitles {
    pub invalid: usize,
    pub unreadable: usize,
}

#[derive(Debug, Default)]
pub struct UnpublishedTitles {
    pub titles: Vec<StoredTitle>,
    pub skipped: SkippedTitles,
}

/// Candidate rows. The filter repeats the predicate of the partial
/// index `idx_session_titles_unpublished`, so settled titles are never visited.
const UNPUBLISHED_TITLES: &str = "\
    SELECT headers.session_key, titles.title, titles.title_event_number, \
           titles.central_published_event_number \
    FROM session_titles AS titles \
    JOIN session_headers AS headers ON headers.session_log_id = titles.session_log_id \
    WHERE titles.central_published_event_number IS NULL \
       OR titles.central_published_event_number != titles.title_event_number \
    ORDER BY titles.title_row_id";

/// Read the local rename even when it predates Central's title limit.
fn stored_title(row: &SqliteRow) -> Result<StoredTitle, SessionLogStoreError> {
    let session_key: String = row
        .try_get("session_key")
        .map_err(SessionLogStoreError::from_sqlx)?;
    let title: String = row
        .try_get("title")
        .map_err(SessionLogStoreError::from_sqlx)?;
    let title_event_number = row
        .try_get("title_event_number")
        .map_err(SessionLogStoreError::from_sqlx)?;
    let central_published_event_number: Option<i64> = row
        .try_get("central_published_event_number")
        .map_err(SessionLogStoreError::from_sqlx)?;
    Ok(StoredTitle {
        session_key: SessionLogKey::new(session_key),
        title,
        title_event_number: stored_count(title_event_number, "title_event_number")?,
        central_published_event_number: central_published_event_number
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
        .fetch_optional(self.connection.get().await?)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?
        .as_ref()
        .map(stored_title)
        .transpose()
    }

    /// Return publishable renames and count the rows skipped on this pass.
    pub async fn unpublished_titles(&mut self) -> Result<UnpublishedTitles, SessionLogStoreError> {
        let rows = sqlx::query(UNPUBLISHED_TITLES)
            .fetch_all(self.connection.get().await?)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        let mut batch = UnpublishedTitles::default();
        for row in &rows {
            match stored_title(row) {
                Ok(title) if title.needs_publish() => batch.titles.push(title),
                Ok(_) => batch.skipped.invalid += 1,
                Err(_) => batch.skipped.unreadable += 1,
            }
        }
        Ok(batch)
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
        .execute(self.connection.get().await?)
        .await
        .map(|_| ())
        .map_err(SessionLogStoreError::from_sqlx)
    }
}

#[cfg(test)]
#[path = "session_title_store_test.rs"]
mod tests;
