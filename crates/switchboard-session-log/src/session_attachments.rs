//! Upload bytes are private to the writer. Receipt projection owns their lifetime.
use crate::attachment_records::{AttachmentBody, StoredUpload, Upload};
use crate::{
    AdmittedPart, CommandEvent, ReceiptAction, SessionLogStore, SessionLogStoreError as Error,
    WaitingEntryChange,
};
use sqlx::{Row, SqliteConnection};
use switchboard_session_payloads::{
    AttachmentId,
    session_client::{AttachmentMediaType, AttachmentName},
};
use workspace_ids::PersonId;

pub const LIFETIME_MS: i64 = 600_000;
const SESSION_MAX: i64 = 128 * 1024 * 1024;
const PRUNE_EXPIRED: &str = "DELETE FROM session_attachments WHERE rowid IN (
    SELECT rowid FROM session_attachments INDEXED BY session_attachment_expiry
    WHERE expires_at_ms <= ? AND claimed_by_request_id IS NULL ORDER BY expires_at_ms LIMIT 64)";
const AT_CAPACITY: &str =
    "SELECT 1 FROM session_attachments WHERE session_log_id=? LIMIT 1 OFFSET 255";
const RELEASE_CLAIM: &str =
    "DELETE FROM session_attachments WHERE session_log_id=? AND claimed_by_request_id=?";

pub(crate) async fn sweep_expired(db: &mut SqliteConnection, now: i64) -> Result<u64, Error> {
    Ok(sqlx::query(PRUNE_EXPIRED)
        .bind(now)
        .execute(db)
        .await
        .map_err(Error::from_sqlx)?
        .rows_affected())
}

pub(crate) async fn release_claim(
    db: &mut SqliteConnection,
    session: &str,
    request: &str,
) -> Result<(), Error> {
    sqlx::query(RELEASE_CLAIM)
        .bind(session)
        .bind(request)
        .execute(db)
        .await
        .map_err(Error::from_sqlx)?;
    Ok(())
}

impl SessionLogStore {
    pub async fn prior_upload(
        &mut self,
        session: &str,
        request: &str,
        now: i64,
    ) -> Result<Option<StoredUpload>, Error> {
        let db = self.connection.get().await?;
        sweep_expired(db, now).await?;
        let row=sqlx::query("SELECT attachment_id,sender_person_id,encoded_len,encoded_sha256,raw_bytes,expires_at_ms IS NULL AS claimed,COALESCE(expires_at_ms,created_at+?) AS expiry FROM session_attachments WHERE session_log_id=? AND upload_request_id=?")
            .bind(LIFETIME_MS).bind(session).bind(request).fetch_optional(db).await.map_err(Error::from_sqlx)?;
        row.map(|r| {
            let text = |field| r.try_get::<String, _>(field).map_err(Error::from_sqlx);
            let number = |field: &'static str| {
                u64::try_from(r.try_get::<i64, _>(field).map_err(Error::from_sqlx)?)
                    .map_err(|_| Error::InvalidRow(field))
            };
            Ok(StoredUpload {
                id: text("attachment_id")?
                    .parse()
                    .map_err(|_| Error::InvalidRow("attachment_id"))?,
                sender: text("sender_person_id")?
                    .parse()
                    .map_err(|_| Error::InvalidRow("sender_person_id"))?,
                encoded_len: number("encoded_len")?,
                encoded_hash: text("encoded_sha256")?
                    .parse()
                    .map_err(|_| Error::InvalidRow("encoded_sha256"))?,
                bytes: number("raw_bytes")?,
                expires_at_ms: number("expiry")?,
                claimed: r.try_get("claimed").map_err(Error::from_sqlx)?,
            })
        })
        .transpose()
    }

    pub async fn store_upload(
        &mut self,
        session: &str,
        input: Upload,
        now: i64,
    ) -> Result<Option<StoredUpload>, Error> {
        AttachmentName::parse(&input.name).ok_or(Error::InvalidRow("name"))?;
        AttachmentMediaType::parse(&input.media_type).ok_or(Error::InvalidRow("media_type"))?;
        let id = self.ids.mint_text(now);
        let expiry = now.saturating_add(LIFETIME_MS);
        let size = i64::try_from(input.body.len()).map_err(|_| Error::InvalidRow("raw_bytes"))?;
        let mut tx = sqlx::Connection::begin_with(self.connection.get().await?, "BEGIN IMMEDIATE")
            .await
            .map_err(Error::from_sqlx)?;
        // Begin has already spent this upload's single expiry batch. The
        // indexed 256th row includes claims and bounds the following sum.
        if sqlx::query_scalar::<_, i64>(AT_CAPACITY)
            .bind(session)
            .fetch_optional(&mut *tx)
            .await
            .map_err(Error::from_sqlx)?
            .is_some()
        {
            return Ok(None);
        }
        let total: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(raw_bytes),0) FROM session_attachments WHERE session_log_id=?",
        )
        .bind(session)
        .fetch_one(&mut *tx)
        .await
        .map_err(Error::from_sqlx)?;
        if total < 0 || total.saturating_add(size) > SESSION_MAX {
            return Ok(None);
        }
        sqlx::query("INSERT INTO session_attachments(attachment_id,session_log_id,upload_request_id,sender_person_id,media_type,name,raw_bytes,raw_sha512,encoded_len,encoded_sha256,body,expires_at_ms,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&id).bind(session).bind(input.request_id).bind(input.sender.as_str()).bind(input.media_type).bind(input.name)
            .bind(size).bind(input.raw_hash).bind(i64::try_from(input.encoded_len).map_err(|_|Error::InvalidRow("encoded_len"))?)
            .bind(input.encoded_hash.as_str()).bind(input.body).bind(expiry).bind(now).bind(now).execute(&mut *tx).await.map_err(Error::from_sqlx)?;
        tx.commit().await.map_err(Error::from_sqlx)?;
        Ok(Some(StoredUpload {
            id: id.parse().map_err(|_| Error::InvalidRow("attachment_id"))?,
            sender: input.sender,
            encoded_len: input.encoded_len,
            encoded_hash: input.encoded_hash,
            bytes: size.unsigned_abs(),
            expires_at_ms: expiry.unsigned_abs(),
            claimed: false,
        }))
    }

    pub async fn prompt_attachment(
        &mut self,
        key: &crate::SessionLogKey,
        sender: &PersonId,
        id: &AttachmentId,
        claim: Option<&str>,
        now: i64,
    ) -> Result<Option<AttachmentBody>, Error> {
        let row=sqlx::query("SELECT media_type,name,raw_bytes,raw_sha512,body FROM session_attachments WHERE attachment_id=? AND session_log_id=(SELECT session_log_id FROM session_headers WHERE session_key=?) AND sender_person_id=? AND claimed_by_request_id IS ? AND (claimed_by_request_id IS NOT NULL OR expires_at_ms>?)")
            .bind(id.as_str()).bind(key.as_str()).bind(sender.as_str()).bind(claim).bind(now).fetch_optional(self.connection.get().await?).await.map_err(Error::from_sqlx)?;
        row.map(|r| {
            let bytes = u64::try_from(r.try_get::<i64, _>("raw_bytes").map_err(Error::from_sqlx)?)
                .map_err(|_| Error::InvalidRow("raw_bytes"))?;
            let name = AttachmentName::parse(r.try_get("name").map_err(Error::from_sqlx)?)
                .ok_or(Error::InvalidRow("name"))?;
            let media_type =
                AttachmentMediaType::parse(r.try_get("media_type").map_err(Error::from_sqlx)?)
                    .ok_or(Error::InvalidRow("media_type"))?;
            Ok(AttachmentBody {
                part: AdmittedPart::Attachment {
                    attachment_id: id.clone(),
                    media_type: media_type.as_str().to_owned(),
                    name: name.as_str().to_owned(),
                    bytes,
                },
                hash: r.try_get("raw_sha512").map_err(Error::from_sqlx)?,
                body: r.try_get("body").map_err(Error::from_sqlx)?,
            })
        })
        .transpose()
    }
}

/// The caller rolls back this member's savepoint on the first unclaimable file.
pub(crate) async fn claim_files(
    db: &mut SqliteConnection,
    session: &str,
    request: &str,
    event: &CommandEvent,
    now: i64,
) -> Result<bool, Error> {
    match event {
        CommandEvent::Received { receipt } | CommandEvent::Queued { receipt, .. } => {
            let ReceiptAction::Prompt { prompt } = &receipt.action else {
                return Ok(true);
            };
            for part in &prompt.parts {
                if let AdmittedPart::Attachment {
                    attachment_id,
                    media_type,
                    name,
                    bytes,
                } = part
                {
                    let result=sqlx::query("UPDATE session_attachments SET claimed_by_request_id=?,expires_at_ms=NULL,updated_at=? WHERE attachment_id=? AND session_log_id=? AND sender_person_id=? AND claimed_by_request_id IS NULL AND expires_at_ms>? AND media_type=? AND name=? AND raw_bytes=?")
                        .bind(request).bind(now).bind(attachment_id.as_str()).bind(session).bind(receipt.sender.as_str()).bind(now).bind(media_type).bind(name)
                        .bind(i64::try_from(*bytes).map_err(|_|Error::InvalidRow("raw_bytes"))?).execute(&mut *db).await.map_err(Error::from_sqlx)?;
                    if result.rows_affected() != 1 {
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        }

        _ => Ok(true),
    }
}

pub(crate) async fn project_command(
    db: &mut SqliteConnection,
    session: &str,
    request: &str,
    event: &CommandEvent,
    now: i64,
) -> Result<(), Error> {
    let release = match event {
        CommandEvent::Placed { .. } | CommandEvent::Ended { .. } | CommandEvent::Refused { .. } => {
            request
        }
        CommandEvent::EntryChanged {
            target_request_id,
            change: WaitingEntryChange::PulledBack,
        } => {
            sqlx::query("UPDATE session_attachments SET claimed_by_request_id=NULL,expires_at_ms=?,updated_at=? WHERE session_log_id=? AND claimed_by_request_id=?")
                .bind(now.saturating_add(LIFETIME_MS)).bind(now).bind(session).bind(target_request_id.as_str()).execute(db).await.map_err(Error::from_sqlx)?;
            return Ok(());
        }
        CommandEvent::EntryChanged {
            target_request_id,
            change: WaitingEntryChange::Cancelled | WaitingEntryChange::Expired,
        } => target_request_id.as_str(),
        _ => return Ok(()),
    };
    release_claim(db, session, release).await
}
impl SessionLogStore {
    pub async fn release_immediate_files(
        &mut self,
        key: &crate::SessionLogKey,
        request: &str,
    ) -> Result<(), Error> {
        if let Some(head) = self.head(key).await? {
            release_claim(self.connection.get().await?, &head.session_log_id, request).await?;
        }
        Ok(())
    }
    pub async fn release_ended_files(&mut self, key: &crate::SessionLogKey) -> Result<(), Error> {
        sqlx::query("DELETE FROM session_attachments WHERE session_log_id=(SELECT session_log_id FROM session_headers WHERE session_key=?) AND claimed_by_request_id IS NOT NULL")
        .bind(key.as_str()).execute(self.connection.get().await?).await.map_err(Error::from_sqlx)?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "session_attachments_test.rs"]
mod tests;
