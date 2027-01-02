//! Keep intent and all request answers change in the same transaction as visibility.
use super::{
    Error, Event, ProviderOperationStore, SideReceipt, SideTargetRow, StoredSideSession, TTL_MS,
    stamp,
};
use crate::side_session_records::{KeepRejection, LeaseLifetime};
use collaboration_protocol::SessionRef;
use sqlite_storage_maintenance::TransactionStart;
use workspace_ids::{RequestId, SessionReadAddress};

impl ProviderOperationStore {
    pub async fn confirm_side_binding(
        &mut self,
        opening: &crate::side_session_records::SideOpening,
        now_ms: i64,
    ) -> Result<SideReceipt, Error> {
        let target = SessionRef {
            endpoint: opening.endpoint.clone(),
            session_id: opening
                .child
                .session_id
                .to_string()
                .try_into()
                .map_err(|_| Error::InvalidIdentity)?,
        };
        let saved = self.side_session(&target).await?.ok_or(Error::NotFound)?;
        if saved.id != opening.id
            || saved.owner != opening.owner
            || saved.lease != opening.lease
            || saved.request != opening.request
            || saved.parent != opening.parent.session_id
            || saved.workspace != opening.workspace
            || !matches!(
                saved.lifetime,
                LeaseLifetime::Unfollowed { .. } | LeaseLifetime::Followed
            )
        {
            return Err(Error::TransitionConflict);
        }
        let at = stamp(now_ms)?;
        let receipt = SideReceipt::Opened {
            parent: opening.parent.clone(),
            child: opening.child.clone(),
            lease: opening.lease.clone(),
            workspace: opening.workspace.clone(),
        };
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        receipt
            .insert(
                &mut tx,
                &opening.request,
                &opening.owner,
                Some(&opening.id),
                &at,
            )
            .await?;
        tx.commit().await?;
        self.side_wake().notify_one();
        Ok(receipt)
    }

    pub async fn pending_side_keeps(&mut self) -> Result<Vec<SessionRef>, Error> {
        let rows =
            sqlx::query_file_as!(SideTargetRow, "src/queries/side_sessions/side_keeping.sql")
                .fetch_all(self.connection_mut().await?)
                .await?;
        Ok(self
            .readable_side_rows(rows)
            .await?
            .into_iter()
            .map(|side| side.child)
            .collect())
    }

    pub async fn begin_side_keep(
        &mut self,
        side: &StoredSideSession,
        child: &SessionReadAddress,
        request: &RequestId,
        now_ms: i64,
    ) -> Result<(), Error> {
        let id = side.id.as_str();
        side.lifetime.advance(Event::BeginKeep {
            request_id: request.clone(),
            now_ms,
        })?;
        let rid = request.as_str();
        let at = stamp(now_ms)?;
        if child.session_id.as_str() != String::from(side.child.session_id.clone()) {
            return Err(Error::InvalidIdentity);
        }
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        let result=sqlx::query!("UPDATE ephemeral_side_sessions SET state='keeping', keep_request_id=COALESCE(keep_request_id,?),unfollowed_since_ms=NULL,expires_at_ms=NULL,updated_at=?
            WHERE side_session_id=? AND (state='keeping' OR (state='active' AND (expires_at_ms IS NULL OR expires_at_ms>?)))",rid,at,id,now_ms)
            .execute(&mut *tx).await?;
        if result.rows_affected() != 1 {
            return Err(Error::TransitionConflict);
        }
        SideReceipt::KeepPending {
            child: child.clone(),
        }
        .insert(&mut tx, request, &side.owner, Some(&side.id), &at)
        .await?;
        tx.commit().await?;
        self.side_wake().notify_one();
        Ok(())
    }

    /// Call only after a definite answer. A transport failure during reconciliation
    /// says nothing about the original promotion.
    pub async fn settle_side_keep(
        &mut self,
        side: &StoredSideSession,
        promoted: bool,
        followed: bool,
        now_ms: i64,
    ) -> Result<SideReceipt, Error> {
        let LeaseLifetime::Keeping(request) = &side.lifetime else {
            return Err(Error::TransitionConflict);
        };
        let Some((SideReceipt::KeepPending { child }, _)) =
            self.side_receipt(&side.owner, request).await?
        else {
            return Err(Error::InvalidRecord);
        };
        if child.session_id.as_str() != String::from(side.child.session_id.clone()) {
            return Err(Error::InvalidRecord);
        }
        let id = side.id.as_str();
        let rid = request.as_str();
        let at = stamp(now_ms)?;
        let event = if promoted {
            Event::KeepPromoted
        } else {
            Event::KeepRejected {
                followed,
                now_ms,
                ttl_ms: TTL_MS,
            }
        };
        let lifetime = side.lifetime.advance(event)?;
        let (since, expires) = if lifetime == LeaseLifetime::Kept {
            (None, None)
        } else {
            lifetime.active_times()?
        };
        let (next, answer, link) = if lifetime == LeaseLifetime::Kept {
            ("kept", SideReceipt::Kept { session: child }, Some(id))
        } else {
            (
                "active",
                SideReceipt::KeepRefused(KeepRejection::RegistrationFailed),
                None,
            )
        };
        let json = serde_json::to_string(&answer).map_err(|_| Error::InvalidRecord)?;
        let owner = side.owner.as_str();
        if promoted {
            self.session_row_writes()
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.note_binding_write(&String::from(side.child.session_id.clone()));
        }
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        let result=sqlx::query!("UPDATE ephemeral_side_sessions SET state=?,keep_request_id=NULL,updated_at=?,unfollowed_since_ms=?,expires_at_ms=?
            WHERE side_session_id=? AND state='keeping' AND keep_request_id=?",next,at,since,expires,id,rid)
            .execute(&mut *tx).await?;
        if result.rows_affected() != 1 {
            return Err(Error::TransitionConflict);
        }
        let receipts=sqlx::query!("UPDATE ephemeral_side_requests SET outcome_json=?,updated_at=?,side_session_id=? WHERE side_session_id=? AND action='keep' AND owner_person_id=?",json,at,link,id,owner)
            .execute(&mut *tx).await?;
        if receipts.rows_affected() == 0 {
            return Err(Error::InvalidRecord);
        }
        tx.commit().await?;
        self.side_wake().notify_one();
        Ok(answer)
    }

    pub async fn record_side_replay(
        &mut self,
        side: &StoredSideSession,
        request: &RequestId,
        answer: &SideReceipt,
        now_ms: i64,
    ) -> Result<(), Error> {
        if !matches!(
            (&side.lifetime, answer),
            (LeaseLifetime::Kept, SideReceipt::Kept { .. })
                | (LeaseLifetime::Disposed, SideReceipt::Disposed)
        ) {
            return Err(Error::TransitionConflict);
        }
        let at = stamp(now_ms)?;
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        answer
            .insert(&mut tx, request, &side.owner, Some(&side.id), &at)
            .await?;
        tx.commit().await?;
        self.side_wake().notify_one();
        Ok(())
    }
}
