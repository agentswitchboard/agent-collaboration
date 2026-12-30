//! Durable side leases. A follow transition is for the first or last authorized
//! stream only. The caller serializes transitions with provider effects.
use crate::side_session_records::{
    LeaseLifetime, SideOpening, SideReceipt, SideSessionState, StoredSideSession,
};
use crate::{
    ProviderOperationStore, ProviderOperationStoreError as Error,
    provider_operation_store::OneStatementWrite,
    provider_session_registration::decode_provider_target,
};
use collaboration_protocol::SessionRef;
use sqlite_storage_maintenance::TransactionStart;
use workspace_ids::{PersonId, RequestId, SideLeaseId, SideSessionId, WorkspaceId};

const SIDE_TTL_SECONDS: u32 = 600;

fn deadline(now: i64) -> Result<i64, Error> {
    if now < 0 {
        return Err(Error::InvalidRecord);
    }
    now.checked_add(i64::from(SIDE_TTL_SECONDS) * 1000)
        .ok_or(Error::InvalidRecord)
}

fn stamp(now: i64) -> Result<String, Error> {
    chrono::DateTime::from_timestamp_millis(now)
        .filter(|_| now >= 0)
        .map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .ok_or(Error::InvalidRecord)
}

fn parse<T: std::str::FromStr>(text: &str) -> Result<T, Error> {
    text.parse().map_err(|_| Error::InvalidRecord)
}

fn state(value: &str) -> Result<SideSessionState, Error> {
    match value {
        "keeping" => Ok(SideSessionState::Keeping),
        "active" => Ok(SideSessionState::Active),
        "kept" => Ok(SideSessionState::Kept),
        "disposed" => Ok(SideSessionState::Disposed),
        _ => Err(Error::InvalidRecord),
    }
}

impl SideReceipt {
    async fn insert(
        &self,
        db: &mut sqlx::SqliteConnection,
        request: &RequestId,
        owner: &PersonId,
        side: Option<&SideSessionId>,
        at: &str,
    ) -> Result<(), Error> {
        let action = self.action();
        let json = serde_json::to_string(self).map_err(|_| Error::InvalidRecord)?;
        let id = request.as_str();
        let person = owner.as_str();
        let side = side.map(SideSessionId::as_str);
        sqlx::query_file!(
            "src/queries/side_receipt.sql",
            id,
            person,
            side,
            action,
            json,
            at,
            at
        )
        .execute(db)
        .await?;
        Ok(())
    }
}

struct SideTargetRow {
    service_id: String,
    endpoint_id: String,
    child_session_id: String,
}
impl SideTargetRow {
    fn target(self) -> Result<SessionRef, Error> {
        decode_provider_target(self.service_id, self.endpoint_id, self.child_session_id)
    }
}

impl ProviderOperationStore {
    /// Record a completed request that made no change to a lease. Successful
    /// transitions must write their receipt in the same transaction as the row.
    pub async fn record_side_rejection(
        &mut self,
        owner: &PersonId,
        request: &RequestId,
        receipt: &SideReceipt,
        now_ms: i64,
    ) -> Result<(), Error> {
        if !receipt.consistent_with(None) {
            return Err(Error::InvalidRecord);
        }
        let at = stamp(now_ms)?;
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        receipt.insert(&mut tx, request, owner, None, &at).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn side_receipt(
        &mut self,
        owner: &PersonId,
        request: &RequestId,
    ) -> Result<Option<(SideReceipt, Option<SideSessionState>)>, Error> {
        let person = owner.as_str();
        let id = request.as_str();
        let Some(row) = sqlx::query_file!("src/queries/side_status.sql", id, person)
            .fetch_optional(&mut self.connection)
            .await?
        else {
            return Ok(None);
        };
        let receipt: SideReceipt =
            serde_json::from_str(&row.outcome_json).map_err(|_| Error::InvalidRecord)?;
        let current = row.state.as_deref().map(state).transpose()?;
        if !receipt.consistent_with(current)
            || receipt.action() != row.action
            || current.is_some() != row.side_session_id.is_some()
        {
            return Err(Error::InvalidRecord);
        }
        if let Some(id) = &row.side_session_id {
            parse::<SideSessionId>(id)?;
        }
        Ok(Some((receipt, current)))
    }

    /// Reserve the invisible identity before the provider launch can enter any
    /// inventory. A request is answered only after registration has committed.
    pub async fn reserve_side_binding(
        &mut self,
        opening: &SideOpening,
        now_ms: i64,
    ) -> Result<(), Error> {
        if self
            .side_receipt(&opening.owner, &opening.request)
            .await?
            .is_some()
        {
            return Err(Error::TransitionConflict);
        }
        if opening.child.machine_id != opening.parent.machine_id
            || opening.child.session_id == opening.parent.session_id
        {
            return Err(Error::InvalidIdentity);
        }
        let service = String::from(opening.endpoint.service_id.clone());
        let endpoint = String::from(opening.endpoint.endpoint_id.clone());
        let child = opening.child.session_id.as_str();
        let parent = opening.parent.session_id.as_str();
        let id = opening.id.as_str();
        let request = opening.request.as_str();
        let lease = opening.lease.as_str();
        let person = opening.owner.as_str();
        let workspace = opening.workspace.as_ref().map(WorkspaceId::as_str);
        let expires = deadline(now_ms)?;
        let at = stamp(now_ms)?;
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        sqlx::query_file!(
            "src/queries/side_open.sql",
            id,
            request,
            lease,
            person,
            workspace,
            service,
            endpoint,
            parent,
            child,
            now_ms,
            expires,
            at,
            at
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.side_wake().notify_one();
        Ok(())
    }

    pub async fn side_session(
        &mut self,
        child: &SessionRef,
    ) -> Result<Option<StoredSideSession>, Error> {
        let service = String::from(child.endpoint.service_id.clone());
        let endpoint = String::from(child.endpoint.endpoint_id.clone());
        let agent = String::from(child.session_id.clone());
        let Some(row) = sqlx::query_file!("src/queries/side_lookup.sql", service, endpoint, agent)
            .fetch_optional(&mut self.connection)
            .await?
        else {
            return Ok(None);
        };
        let lifetime = match (
            state(&row.state)?,
            row.keep_request_id.as_deref(),
            row.unfollowed_since_ms,
            row.expires_at_ms,
        ) {
            (SideSessionState::Keeping, Some(request), None, None) => {
                LeaseLifetime::Keeping(parse(request)?)
            }
            (SideSessionState::Active, None, None, None) => LeaseLifetime::Followed,
            (SideSessionState::Active, None, Some(since_ms), Some(expires_ms))
                if deadline(since_ms)? == expires_ms =>
            {
                LeaseLifetime::Unfollowed {
                    since_ms,
                    expires_ms,
                }
            }
            (SideSessionState::Kept, None, None, None) => LeaseLifetime::Kept,
            (SideSessionState::Disposed, None, None, None) => LeaseLifetime::Disposed,
            _ => return Err(Error::InvalidRecord),
        };
        Ok(Some(StoredSideSession {
            id: parse(&row.side_session_id)?,
            request: parse(&row.request_id)?,
            owner: parse(&row.owner_person_id)?,
            lease: parse(&row.lease_id)?,
            parent: parse(&row.parent_session_id)?,
            workspace: row.parent_workspace_id.as_deref().map(parse).transpose()?,
            child: child.clone(),
            lifetime,
        }))
    }

    pub async fn restart_side_follows(&mut self, now_ms: i64) -> Result<(), Error> {
        let at = stamp(now_ms)?;
        let expires = deadline(now_ms)?;
        sqlx::query_file!("src/queries/side_restart.sql", now_ms, expires, at)
            .execute_as_transaction(self)
            .await?;
        Ok(())
    }

    pub async fn due_side_sessions(&mut self, now_ms: i64) -> Result<Vec<SessionRef>, Error> {
        sqlx::query_file_as!(SideTargetRow, "src/queries/side_due.sql", now_ms)
            .fetch_all(&mut self.connection)
            .await?
            .into_iter()
            .map(SideTargetRow::target)
            .collect()
    }

    pub async fn active_side_children(
        &mut self,
        parent: &SessionRef,
    ) -> Result<Vec<SessionRef>, Error> {
        let service = String::from(parent.endpoint.service_id.clone());
        let endpoint = String::from(parent.endpoint.endpoint_id.clone());
        let agent = String::from(parent.session_id.clone());
        sqlx::query_file_as!(
            SideTargetRow,
            "src/queries/side_children.sql",
            service,
            endpoint,
            agent
        )
        .fetch_all(&mut self.connection)
        .await?
        .into_iter()
        .map(SideTargetRow::target)
        .collect()
    }

    pub async fn set_side_followed(
        &mut self,
        side: &StoredSideSession,
        person: &PersonId,
        lease: &SideLeaseId,
        followed: bool,
        now_ms: i64,
    ) -> Result<(), Error> {
        let at = stamp(now_ms)?;
        let since = (!followed).then_some(now_ms);
        let expires = since.map(deadline).transpose()?;
        let id = side.id.as_str();
        let owner = person.as_str();
        let lease = lease.as_str();
        let result = sqlx::query_file!(
            "src/queries/side_follow.sql",
            since,
            expires,
            at,
            id,
            owner,
            lease,
            since,
            now_ms,
            since
        )
        .execute_as_transaction(self)
        .await?;
        if result.rows_affected() != 1 {
            return Err(Error::TransitionConflict);
        }
        Ok(())
    }

    /// Records the confirmed terminal effect and its answer together. The caller must
    /// settle the external operation first. Never pass an uncertain promotion here.
    pub async fn finish_side_session(
        &mut self,
        side: &StoredSideSession,
        receipt: Option<(&RequestId, &SideReceipt)>,
        now_ms: i64,
    ) -> Result<(), Error> {
        let next = match receipt {
            Some((_, SideReceipt::Disposed)) | None => "disposed",
            _ => return Err(Error::InvalidRecord),
        };
        let at = stamp(now_ms)?;
        let id = side.id.as_str();
        let person = side.owner.as_str();
        let lease = side.lease.as_str();
        // BindingChanges ignores commits unless the inventory write counter advanced.
        self.session_row_writes()
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.note_binding_write(&String::from(side.child.session_id.clone()));
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        let result = sqlx::query_file!("src/queries/side_finish.sql", next, at, id, person, lease)
            .execute(&mut *tx)
            .await?;
        if result.rows_affected() != 1 {
            return Err(Error::TransitionConflict);
        }
        if let Some((request, reply)) = receipt {
            reply
                .insert(&mut tx, request, &side.owner, Some(&side.id), &at)
                .await?;
        }
        tx.commit().await?;
        self.side_follows.retired.push(side.child.clone());
        self.side_wake().notify_one();
        Ok(())
    }
}

#[path = "side_promotion.rs"]
mod promotion;

impl ProviderOperationStore {
    /// Probe only the addresses in one page of the binding snapshot.
    pub async fn hidden_side_bindings(
        &mut self,
        keys: &[(&str, &str, &str)],
    ) -> Result<Vec<usize>, Error> {
        let json = serde_json::to_string(keys).map_err(|_| Error::InvalidRecord)?;
        sqlx::query_file!("src/queries/side_hidden_bindings.sql", json)
            .fetch_all(&mut self.connection)
            .await?
            .into_iter()
            .map(|row| {
                usize::try_from(row.position)
                    .ok()
                    .filter(|i| *i < keys.len())
                    .ok_or(Error::InvalidRecord)
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "ephemeral_side_sessions_test.rs"]
mod tests;

impl ProviderOperationStore {
    pub fn side_wake(&self) -> std::sync::Arc<tokio::sync::Notify> {
        self.side_follows.wake.clone()
    }

    pub fn side_followed(&self, side: &StoredSideSession) -> bool {
        self.side_follows
            .live
            .get(&side.lease)
            .is_some_and(|guard| guard.strong_count() > 0)
    }

    pub async fn flush_side_disconnects(&mut self) -> Result<(), Error> {
        loop {
            let pending = self
                .side_follows
                .ended
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pop();
            let Some((child, at)) = pending else {
                return Ok(());
            };
            let result = async {
                if let Some(side) = self.side_session(&child).await?
                    && !self.side_followed(&side)
                {
                    self.side_follows.live.remove(&side.lease);
                    if matches!(side.lifetime, LeaseLifetime::Followed) {
                        self.set_side_followed(&side, &side.owner, &side.lease, false, at)
                            .await?;
                    }
                }
                Ok(())
            }
            .await;
            if result.is_err() {
                self.side_follows
                    .ended
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push((child, at));
                return result;
            }
        }
    }

    pub async fn follow_side(
        &mut self,
        side: &StoredSideSession,
        now: Box<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<Box<dyn Send + Sync>, Error> {
        use std::sync::{Arc, Weak};
        if let Some(live) = self
            .side_follows
            .live
            .get(&side.lease)
            .and_then(Weak::upgrade)
        {
            return Ok(Box::new(live));
        }
        if matches!(side.lifetime, LeaseLifetime::Unfollowed { .. }) {
            self.set_side_followed(side, &side.owner, &side.lease, true, now())
                .await?;
        }
        let live = Arc::new(crate::side_session_records::SideStream {
            child: side.child.clone(),
            now,
            ended: self.side_follows.ended.clone(),
            wake: self.side_wake(),
        });
        self.side_follows
            .live
            .insert(side.lease.clone(), Arc::downgrade(&live));
        Ok(Box::new(live))
    }
}

impl ProviderOperationStore {
    pub async fn dispose_side_children(
        &mut self,
        parent: &SessionRef,
        now_ms: i64,
    ) -> Result<(), Error> {
        loop {
            let children = self.active_side_children(parent).await?;
            if children.is_empty() {
                return Ok(());
            }
            for child in children {
                let side = self
                    .side_session(&child)
                    .await?
                    .ok_or(Error::InvalidRecord)?;
                self.finish_side_session(&side, None, now_ms).await?;
            }
        }
    }
    pub async fn sweep_side_sessions(&mut self, now_ms: i64) -> Result<Vec<SessionRef>, Error> {
        self.flush_side_disconnects().await?;
        loop {
            let due = self.due_side_sessions(now_ms).await?;
            if due.is_empty() {
                return Ok(std::mem::take(&mut self.side_follows.retired));
            }
            for child in due {
                let side = self
                    .side_session(&child)
                    .await?
                    .ok_or(Error::InvalidRecord)?;
                self.finish_side_session(&side, None, now_ms).await?;
            }
        }
    }
}

impl ProviderOperationStore {
    /// Recover cleanup interrupted after local disposal and before Central end.
    /// Probe the registration walk's existing pages rather than old tombstones.
    pub async fn recover_side_cleanup(
        &mut self,
        targets: &[SessionRef],
        now_ms: i64,
    ) -> Result<(), Error> {
        for page in targets.chunks(128) {
            let keys: Vec<_> = page
                .iter()
                .map(|target| {
                    (
                        String::from(target.endpoint.service_id.clone()),
                        String::from(target.endpoint.endpoint_id.clone()),
                        String::from(target.session_id.clone()),
                    )
                })
                .collect();
            let refs: Vec<_> = keys
                .iter()
                .map(|(service, endpoint, session)| {
                    (service.as_str(), endpoint.as_str(), session.as_str())
                })
                .collect();
            for index in self.hidden_side_bindings(&refs).await? {
                let target = page.get(index).ok_or(Error::InvalidRecord)?;
                let Some(side) = self.side_session(target).await? else {
                    continue;
                };
                match side.lifetime {
                    LeaseLifetime::Disposed => self.side_follows.retired.push(target.clone()),
                    LeaseLifetime::Followed | LeaseLifetime::Unfollowed { .. } => {
                        if self.session_desired_state_by_id(&side.parent).await?
                            == Some(
                                switchboard_session_store_contracts::SessionDesiredState::Archived,
                            )
                        {
                            self.dispose_side_children(
                                &SessionRef {
                                    endpoint: target.endpoint.clone(),
                                    session_id: side
                                        .parent
                                        .to_string()
                                        .try_into()
                                        .map_err(|_| Error::InvalidRecord)?,
                                },
                                now_ms,
                            )
                            .await?;
                        }
                    }
                    LeaseLifetime::Keeping(_) | LeaseLifetime::Kept => {}
                }
            }
        }
        if !self.side_follows.retired.is_empty() {
            self.side_wake().notify_one();
        }
        Ok(())
    }
}
