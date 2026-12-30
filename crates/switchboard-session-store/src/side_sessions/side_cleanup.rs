use super::{
    Error, LeaseLifetime, ProviderOperationStore, SessionRef, SideTargetRow, StoredSideSession,
};
impl ProviderOperationStore {
    pub(super) async fn recovery_side_session(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<StoredSideSession>, Error> {
        match self.side_session(target).await {
            Err(
                error @ (Error::InvalidRecord
                | Error::InvalidIdentity
                | Error::Database(sqlx::Error::ColumnDecode { .. })),
            ) => {
                tracing::warn!(%error,"skipping unreadable side session");
                Ok(None)
            }
            result => result,
        }
    }

    pub(super) async fn readable_side_rows(
        &mut self,
        rows: Vec<SideTargetRow>,
    ) -> Result<Vec<StoredSideSession>, Error> {
        let mut targets = Vec::new();
        for target in rows.into_iter().filter_map(SideTargetRow::target) {
            if let Some(side) = self.recovery_side_session(&target).await? {
                targets.push(side);
            }
        }
        Ok(targets)
    }

    pub async fn next_side_expiry_ms(&mut self) -> Result<Option<i64>, Error> {
        // A damaged overdue row must neither spin the timer nor mask a future expiry.
        let mut offset = 0_i64;
        loop {
            let Some(row) = sqlx::query_file_as!(
                SideTargetRow,
                "src/queries/side_sessions/next_expiry.sql",
                offset
            )
            .fetch_optional(self.connection_mut().await?)
            .await?
            else {
                return Ok(None);
            };
            if let Some(target) = row.target()
                && let Some(side) = self.recovery_side_session(&target).await?
                && let LeaseLifetime::Unfollowed { expires_ms, .. } = side.lifetime
            {
                return Ok(Some(expires_ms));
            }
            offset += 1;
        }
    }

    pub async fn due_side_sessions(&mut self, now_ms: i64) -> Result<Vec<SessionRef>, Error> {
        Ok(self
            .due_side_rows(now_ms)
            .await?
            .into_iter()
            .map(|side| side.child)
            .collect())
    }

    pub(super) async fn due_side_rows(
        &mut self,
        now_ms: i64,
    ) -> Result<Vec<StoredSideSession>, Error> {
        let mut offset = 0_i64;
        loop {
            let rows = sqlx::query_file_as!(
                SideTargetRow,
                "src/queries/side_sessions/side_due.sql",
                now_ms,
                offset
            )
            .fetch_all(self.connection_mut().await?)
            .await?;
            let more = rows.len() == 64;
            let targets = self.readable_side_rows(rows).await?;
            if !more || !targets.is_empty() {
                return Ok(targets);
            }
            // A whole damaged page must not hide later deadlines.
            offset += 64;
        }
    }

    pub async fn active_side_children(
        &mut self,
        parent: &SessionRef,
    ) -> Result<Vec<SessionRef>, Error> {
        Ok(self
            .active_child_rows(parent)
            .await?
            .into_iter()
            .map(|side| side.child)
            .collect())
    }

    pub(super) async fn active_child_rows(
        &mut self,
        parent: &SessionRef,
    ) -> Result<Vec<StoredSideSession>, Error> {
        let service = String::from(parent.endpoint.service_id.clone());
        let endpoint = String::from(parent.endpoint.endpoint_id.clone());
        let agent = String::from(parent.session_id.clone());
        let mut offset = 0_i64;
        loop {
            let rows = sqlx::query_file_as!(
                SideTargetRow,
                "src/queries/side_sessions/side_children.sql",
                service,
                endpoint,
                agent,
                offset
            )
            .fetch_all(self.connection_mut().await?)
            .await?;
            let more = rows.len() == 64;
            let targets = self.readable_side_rows(rows).await?;
            if !more || !targets.is_empty() {
                return Ok(targets);
            }
            offset += 64;
        }
    }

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
                let Some(side) = self.recovery_side_session(target).await? else {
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
