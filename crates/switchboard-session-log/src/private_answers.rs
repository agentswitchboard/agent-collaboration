//! Side-chat bodies never go through the reader for public item attachments.
use crate::{SessionLogKey, SessionLogStore, SessionLogStoreError};
use switchboard_session_payloads::BodyBlobId;

impl SessionLogStore {
    pub async fn save_private_answer(
        &mut self,
        key: &SessionLogKey,
        request: &str,
        blob: &BodyBlobId,
        digest: &str,
        answer: &str,
        at: i64,
    ) -> Result<(), SessionLogStoreError> {
        if answer.len() > 128 * 1024 {
            return Err(SessionLogStoreError::InvalidRow("side answer length"));
        }
        let result = sqlx::query(SAVE_SQL)
            .bind(blob.as_str())
            .bind(request)
            .bind(digest)
            .bind(answer.as_bytes())
            .bind(answer.as_bytes())
            .bind(at)
            .bind(at)
            .bind(key.as_str())
            .execute(&mut self.connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        if result.rows_affected() != 1 {
            return Err(SessionLogStoreError::InvalidRow("side answer parent"));
        }
        Ok(())
    }
    pub async fn private_answer(
        &mut self,
        key: &SessionLogKey,
        request: &str,
        blob: &BodyBlobId,
        digest: &str,
    ) -> Result<Option<Vec<u8>>, SessionLogStoreError> {
        sqlx::query_scalar(ANSWER_SQL)
            .bind(blob.as_str())
            .bind(key.as_str())
            .bind(request)
            .bind(digest)
            .fetch_optional(&mut self.connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)
    }
}

pub(crate) const ANSWER_SQL:&str="SELECT b.body FROM session_body_blobs b JOIN session_headers h ON h.session_log_id=b.session_log_id
            WHERE b.blob_id=? AND h.session_key=? AND b.request_id=? AND b.body_digest_hex=? AND b.private_answer=1 AND b.released=0 AND length(b.body)<=131072";

pub(crate) const SAVE_SQL:&str="INSERT INTO session_body_blobs (blob_id,session_log_id,request_id,body_digest_hex,media_type,name,full_bytes,is_text,body,released,created_at,updated_at,private_answer)
            SELECT ?,session_log_id,?,?,'text/markdown','',length(?),0,?,0,?,?,1 FROM session_headers WHERE session_key=?";
