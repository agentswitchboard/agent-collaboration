use super::{Error, LeaseLifetime, ProviderOperationStore, SessionRef};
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
