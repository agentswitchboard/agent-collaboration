//! Checked transitions for the managed phase of the existing provider row.

use super::{
    OneStatementWrite, ProviderOperationStore, ProviderOperationStoreError, ProviderSessionRecord,
    SessionRef, StoredProviderRegistration, StoredResumeInputs, encode_json,
};
use crate::provider_session_registration::{
    allows_session_read, decode_provider_target, ends_for_good, validate_target,
};
use sqlx::{Connection, FromRow, Row, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationLaunch, ProviderRegistrationRead,
    ProviderRegistrationState, ProviderSessionBinding, ProviderSessionEnding,
    ReadableProviderRegistration, StoredSessionKind,
};

#[path = "archived_session.rs"]
mod archived_session;
const MANAGED_IDS: &str = "SELECT typeof(target_session_id) AS storage_class, CAST(target_session_id AS BLOB) AS session_bytes FROM provider_session_records";

impl ProviderOperationStore {
    #[cfg(any(test, feature = "test-support"))]
    pub fn lose_next_registration_receipt_for_test(&mut self) {
        self.registration_receipt_fault = true;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_next_registration_save_for_test(&mut self) {
        self.registration_save_fault = true;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_next_registration_reopen_for_test(&mut self) {
        self.registration_reopen_fault
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn registration_reopens_for_test(&self) -> usize {
        self.registration_reopens
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    #[must_use]
    pub fn subscribe_read_scope_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.read_scope_changes.subscribe()
    }

    pub fn restrict_registered_reads(
        &mut self,
        current_enrollment: impl Fn(&SessionRef, &ProviderRegistrationAttachment) -> bool
        + Send
        + Sync
        + 'static,
    ) -> crate::ReadScopeNotifier {
        self.registration_read_scope = Some(Box::new(current_enrollment));
        let notifier = crate::ReadScopeNotifier(self.read_scope_changes.clone());
        notifier.notify();
        notifier
    }

    /// Even an unreadable or ambiguous provider record rules out interactive admission.
    /// We never delete `provider_session_records` rows. Future deletions must preserve the managed ID reservation.
    pub async fn has_any_provider_session_record(
        &mut self,
        session_id: &workspace_ids::SessionId,
    ) -> Result<bool, ProviderOperationStoreError> {
        let target_session_id = session_id.as_str();
        Ok(sqlx::query_scalar!(
            "SELECT 1 FROM provider_session_records WHERE target_session_id = ? LIMIT 1",
            target_session_id,
        )
        .fetch_optional(self.connection_mut().await?)
        .await?
        .is_some())
    }

    /// All phases, including legacy and ended rows, reserve their session ids.
    pub async fn managed_session_ids(
        &mut self,
    ) -> Result<std::collections::BTreeSet<String>, ProviderOperationStoreError> {
        let rows = sqlx::query(MANAGED_IDS)
            .fetch_all(self.connection_mut().await?)
            .await?;
        let mut reserved = std::collections::BTreeSet::new();
        for row in rows {
            let text = row.try_get::<&str, _>("storage_class")? == "text";
            let id = row
                .try_get::<&[u8], _>("session_bytes")
                .ok()
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .and_then(|id| id.parse::<workspace_ids::SessionId>().ok());
            if !text || id.is_none() {
                tracing::warn!(
                    table = "provider_session_records",
                    row_id = "unreadable",
                    reason = "invalid_reservation"
                );
            }
            // This is a deny set. Even a BLOB spelling a valid interactive ID
            // must reserve it, but can never supply a readable registration.
            if let Some(id) = id {
                reserved.insert(String::from(id));
            }
        }
        Ok(reserved)
    }

    #[must_use]
    pub fn allows_attachment_read(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
    ) -> bool {
        self.registration_read_scope
            .as_ref()
            .is_none_or(|admits| admits(target, attachment))
    }

    /// Resolve the exact registered row without returning its binding outside the read scope.
    pub async fn lookup_provider_registration(
        &mut self,
        session_id: &workspace_ids::SessionId,
    ) -> Result<Option<ProviderRegistrationRead>, ProviderOperationStoreError> {
        let Some(registration) = self.read_registered_binding(session_id).await? else {
            return Ok(None);
        };
        let scoped = self
            .registration_read_scope
            .as_ref()
            .is_some_and(|admits| admits(&registration.target, &registration.attachment));
        Ok(Some(if scoped {
            ProviderRegistrationRead::Readable(registration)
        } else {
            ProviderRegistrationRead::Withheld(registration.attachment)
        }))
    }

    /// Read registered membership for a local custody decision. Sealed material
    /// remains subject to the separate registered read scope.
    pub async fn lookup_registered_attachment(
        &mut self,
        session_id: &workspace_ids::SessionId,
    ) -> Result<Option<(SessionRef, ProviderRegistrationAttachment)>, ProviderOperationStoreError>
    {
        Ok(self
            .read_registered_binding(session_id)
            .await?
            .map(|registration| (registration.target, registration.attachment)))
    }

    /// Read non-secret registration scope metadata (target, attachment, and Central session ID)
    /// for local policy-scope matching when the live Central work link is unavailable.
    /// Sealed session secret material remains strictly behind `lookup_provider_registration`.
    pub async fn lookup_registered_scope(
        &mut self,
        session_id: &workspace_ids::SessionId,
    ) -> Result<
        Option<(
            SessionRef,
            ProviderRegistrationAttachment,
            workspace_ids::CentralSessionId,
        )>,
        ProviderOperationStoreError,
    > {
        Ok(self
            .read_registered_binding(session_id)
            .await?
            .map(|registration| {
                (
                    registration.target,
                    registration.attachment,
                    registration.binding.central_session_id,
                )
            }))
    }

    /// The session this Router holds under `session_id`, whichever endpoint holds it, for the
    /// session read directory (`mac-cutover/DEL-15`). None when no endpoint holds it, when more
    /// than one does (a read address names one session), or when the registered read scope
    /// withholds it.
    pub async fn session_target(
        &mut self,
        session_id: &workspace_ids::SessionId,
    ) -> Result<Option<SessionRef>, ProviderOperationStoreError> {
        let target_session_id = session_id.as_str();
        let rows = sqlx::query!(
            "SELECT target_service_id,target_endpoint_id,
                    registration_phase,registration_attachment_json,registration_launch_json,
                    central_session_id,central_settlement_json
             FROM provider_session_records
             WHERE target_session_id=?
             LIMIT 2",
            target_session_id,
        )
        .fetch_all(self.connection_mut().await?)
        .await?;
        let mut rows = rows.into_iter();
        let (Some(row), None) = (rows.next(), rows.next()) else {
            return Ok(None);
        };
        let target = decode_provider_target(
            row.target_service_id,
            row.target_endpoint_id,
            target_session_id.to_owned(),
        )?;
        let readable = StoredProviderRegistration {
            registration_phase: row.registration_phase,
            registration_attachment_json: row.registration_attachment_json,
            registration_launch_json: row.registration_launch_json,
            central_session_id: row.central_session_id,
            central_settlement_json: row.central_settlement_json,
        }
        .allows_session_read(&target, self.registration_read_scope.as_ref())?;
        Ok(readable.then_some(target))
    }

    async fn read_registered_binding(
        &mut self,
        session_id: &workspace_ids::SessionId,
    ) -> Result<Option<ReadableProviderRegistration>, ProviderOperationStoreError> {
        let agent_session_id = session_id.as_str();
        let Some(row) = sqlx::query!(
            "SELECT target_service_id,target_endpoint_id,target_session_id,
                    registration_phase,registration_attachment_json,registration_launch_json,
                    central_session_id,central_settlement_json
             FROM provider_session_records
             WHERE target_session_id=? AND registration_phase IS NOT NULL",
            agent_session_id,
        )
        .fetch_optional(self.connection_mut().await?)
        .await?
        else {
            return Ok(None);
        };

        let target = decode_provider_target(
            row.target_service_id,
            row.target_endpoint_id,
            row.target_session_id,
        )?;
        let stored = StoredProviderRegistration {
            registration_phase: row.registration_phase,
            registration_attachment_json: row.registration_attachment_json,
            registration_launch_json: row.registration_launch_json,
            central_session_id: row.central_session_id,
            central_settlement_json: row.central_settlement_json,
        };
        let ProviderRegistrationState::Registered {
            attachment,
            binding,
        } = stored.decode(&target)?
        else {
            return Ok(None);
        };
        Ok(Some(ReadableProviderRegistration {
            target,
            attachment,
            binding,
        }))
    }

    /// Only registered, readable rows. Reuse the checked registration decoder and
    /// the enrollment predicate used by single-session lookups.
    pub async fn list_registered_attachments(
        &mut self,
    ) -> Result<Vec<(SessionRef, ProviderRegistrationAttachment)>, ProviderOperationStoreError>
    {
        Ok(self
            .list_registered_scopes()
            .await?
            .into_iter()
            .map(|row| (row.target, row.attachment))
            .collect())
    }

    /// Keep the Central session id when joining to encrypted credential rows.
    pub async fn list_registered_scopes(
        &mut self,
    ) -> Result<Vec<ReadableProviderRegistration>, ProviderOperationStoreError> {
        Ok(self
            .unsettled_provider_registrations()
            .await?
            .into_iter()
            .filter_map(|(target, state)| {
                if !allows_session_read(&state, &target, self.registration_read_scope.as_ref()) {
                    return None;
                }
                match state {
                    ProviderRegistrationState::Registered {
                        attachment,
                        binding,
                    } => Some(ReadableProviderRegistration {
                        target,
                        attachment,
                        binding,
                    }),
                    _ => None,
                }
            })
            .collect())
    }

    /// Find durable registrations that may still require work after a restart.
    pub async fn unsettled_provider_registrations(
        &mut self,
    ) -> Result<Vec<(SessionRef, ProviderRegistrationState)>, ProviderOperationStoreError> {
        let rows = sqlx::query(include_str!("queries/unsettled_provider_registrations.sql"))
            .fetch_all(self.connection_mut().await?)
            .await?;
        let mut registrations = Vec::with_capacity(rows.len());
        let mut skipped = std::collections::BTreeSet::new();
        for row in rows {
            let decoded = (|| -> Result<_, ProviderOperationStoreError> {
                let target = decode_provider_target(
                    row.try_get("target_service_id")?,
                    row.try_get("target_endpoint_id")?,
                    row.try_get("target_session_id")?,
                )?;
                let state = StoredProviderRegistration::from_row(&row)?.decode(&target)?;
                Ok((target, state))
            })();
            match decoded {
                Ok(registration) => registrations.push(registration),
                Err(_) => {
                    skipped.insert(row.try_get::<i64, _>("storage_row")?.to_string());
                }
            }
        }
        if skipped != self.reported_unreadable_registrations {
            // Compare the entire set and report recovery too. Harness IDs are
            // opaque strings and may contain sensitive data even when valid.
            let row_ids = skipped.iter().take(20).collect::<Vec<_>>();
            let reason = if skipped.is_empty() {
                "recovered"
            } else {
                "invalid_registration"
            };
            tracing::error!(
                table = "provider_session_records",
                ?row_ids,
                reason,
                "unreadable provider registrations changed"
            );
            self.reported_unreadable_registrations = skipped;
        }
        Ok(registrations)
    }
    pub async fn record_provider_launch(
        &mut self,
        record: &ProviderSessionRecord,
        attachment: &ProviderRegistrationAttachment,
        launch: &ProviderRegistrationLaunch,
    ) -> Result<(), ProviderOperationStoreError> {
        record.validate()?;
        if record.desired_state != switchboard_session_store_contracts::SessionDesiredState::Open {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        validate_target(launch, &record.target)?;
        let service_id = String::from(record.target.endpoint.service_id.clone());
        let endpoint_id = String::from(record.target.endpoint.endpoint_id.clone());
        let agent_session_id = String::from(record.target.session_id.clone());
        let working_directory = String::from(record.working_directory.clone());
        let policy = encode_json(&record.requested_policy)?;
        let creator = encode_json(&record.created_by)?;
        let approver = encode_json(&record.approver)?;
        let resume = StoredResumeInputs::encode(&record.resume)?;
        let attachment = encode_json(attachment)?;
        let parent = match &launch.session_kind {
            StoredSessionKind::Delegate { parent } => Some(parent.as_str()),
            StoredSessionKind::Ordinary {} => None,
        };
        let launch = encode_json(launch)?;
        let inserted = sqlx::query!(
            "INSERT INTO provider_session_records (
                target_service_id,target_endpoint_id,target_session_id,
                working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,
                requested_mode,work_roots_json,scratch_folder,antigravity_account_id,
                registration_phase,registration_attachment_json,registration_launch_json,parent_central_session_id
             ) SELECT ?,?,?,?,?,?,?,?,?,?,?,?,'launched',?,?,?
             WHERE NOT EXISTS (
                SELECT 1 FROM provider_session_records WHERE target_session_id=?
             )",
            service_id,
            endpoint_id,
            agent_session_id,
            working_directory,
            policy,
            creator,
            approver,
            record.updated_at_ms,
            resume.requested_mode,
            resume.work_roots_json,
            resume.scratch_folder,
            record.antigravity_account_id.map(|id| id.to_string()),
            attachment,
            launch,
            parent,
            agent_session_id,
        )
        .execute_as_transaction(self)
        .await?;
        if inserted.rows_affected() == 0 {
            return Err(ProviderOperationStoreError::SessionIdCollision);
        }
        Ok(())
    }

    pub async fn provider_registration_state(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<ProviderRegistrationState>, ProviderOperationStoreError> {
        read_registration_state(self.connection_mut().await?, target).await
    }

    /// Cached readers must apply the current enrollment gate to managed rows.
    pub async fn managed_session_read_denied(
        &mut self,
        target: &SessionRef,
    ) -> Result<bool, ProviderOperationStoreError> {
        if self.registration_read_scope.is_none() {
            return Ok(false);
        }
        let state = self.provider_registration_state(target).await?;
        Ok(state.is_some_and(|state| {
            !allows_session_read(&state, target, self.registration_read_scope.as_ref())
        }))
    }

    /// Resolve an uncertain commit through a fresh read-only SQLite connection.
    pub async fn reopen_registration_state(
        &self,
        target: &SessionRef,
    ) -> Result<Option<ProviderRegistrationState>, ProviderOperationStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        {
            use std::sync::atomic::Ordering;

            self.registration_reopens.fetch_add(1, Ordering::Relaxed);
            if self
                .registration_reopen_fault
                .swap(false, Ordering::Relaxed)
            {
                return Err(ProviderOperationStoreError::Database(
                    sqlx::Error::Protocol(
                        "fixture could not reopen the registration row".to_owned(),
                    ),
                ));
            }
        }
        let options = SqliteConnectOptions::new()
            .filename(&self.database_path)
            .read_only(true);
        let mut reopened = SqliteConnection::connect_with(&options).await?;
        let result = read_registration_state(&mut reopened, target).await;
        reopened.close().await?;
        result
    }
}

async fn read_registration_state(
    connection: &mut SqliteConnection,
    target: &SessionRef,
) -> Result<Option<ProviderRegistrationState>, ProviderOperationStoreError> {
    let service_id = String::from(target.endpoint.service_id.clone());
    let endpoint_id = String::from(target.endpoint.endpoint_id.clone());
    let agent_session_id = String::from(target.session_id.clone());
    sqlx::query_as!(
        StoredProviderRegistration,
        "SELECT registration_phase,registration_attachment_json,registration_launch_json,
                    central_session_id,central_settlement_json
             FROM provider_session_records
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?",
        service_id,
        endpoint_id,
        agent_session_id,
    )
    .fetch_optional(connection)
    .await?
    .map(|stored| stored.decode(target))
    .transpose()
}

impl ProviderOperationStore {
    pub async fn save_provider_registration(
        &mut self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        binding: &ProviderSessionBinding,
        now_ms: i64,
    ) -> Result<(), ProviderOperationStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if std::mem::take(&mut self.registration_save_fault) {
            return Err(ProviderOperationStoreError::Database(
                sqlx::Error::Protocol(
                    "fixture refused the registration save before writing".to_owned(),
                ),
            ));
        }
        if now_ms < 0 {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        let service_id = String::from(target.endpoint.service_id.clone());
        let endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        let agent_session_id = String::from(target.session_id.clone());
        let attachment = encode_json(attachment)?;
        let central_id = binding.central_session_id.as_str();
        let updated = sqlx::query!(
            "UPDATE provider_session_records SET
                registration_phase='registered',registration_launch_json=NULL,
                central_session_id=?,updated_at_ms=MAX(updated_at_ms,?)
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
               AND registration_phase='launched' AND registration_attachment_json=?
               AND registration_launch_json IS NOT NULL AND central_session_id IS NULL
               AND central_settlement_json IS NULL",
            central_id,
            now_ms,
            service_id,
            endpoint_id,
            agent_session_id,
            attachment,
        )
        .execute_as_transaction(self)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(ProviderOperationStoreError::TransitionConflict);
        }
        #[cfg(any(test, feature = "test-support"))]
        if std::mem::take(&mut self.registration_receipt_fault) {
            return Err(ProviderOperationStoreError::Database(
                sqlx::Error::Protocol(
                    "fixture discarded the registration commit receipt".to_owned(),
                ),
            ));
        }
        Ok(())
    }

    /// Both End and EndedSince apply the same terminal transition. A late
    /// answer can neither replace the first settlement nor reopen the row.
    pub async fn settle_provider_registration(
        &mut self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        ending: &ProviderSessionEnding,
        now_ms: i64,
    ) -> Result<bool, ProviderOperationStoreError> {
        if now_ms < 0 {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        let service_id = String::from(target.endpoint.service_id.clone());
        let endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        let agent_session_id = String::from(target.session_id.clone());
        let attachment = encode_json(attachment)?;
        let archive = ends_for_good(ending);
        let (central_id, settlement) = match ending {
            ProviderSessionEnding::Unbound => (None, None),
            ProviderSessionEnding::EnrollmentEnded { central_session_id } => {
                (Some(central_session_id.as_str()), None)
            }
            ProviderSessionEnding::Settled {
                central_session_id,
                settlement,
            } => (
                Some(central_session_id.as_str()),
                Some(encode_json(settlement)?),
            ),
        };
        let updated = sqlx::query!(
            "UPDATE provider_session_records SET
                registration_phase='ended',registration_launch_json=NULL,
                central_session_id=?,central_settlement_json=?,
                desired_state=CASE WHEN ? THEN 'archived' ELSE desired_state END,
                closed_at_ms=CASE WHEN ? THEN NULL ELSE closed_at_ms END,
                updated_at_ms=MAX(updated_at_ms,?)
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
               AND registration_attachment_json=?
               AND (registration_phase='launched' OR
                    (registration_phase='registered' AND central_session_id=?))",
            central_id,
            settlement,
            archive,
            archive,
            now_ms,
            service_id,
            endpoint_id,
            agent_session_id,
            attachment,
            central_id,
        )
        .execute_as_transaction(self)
        .await?;
        Ok(updated.rows_affected() == 1)
    }
}

#[cfg(test)]
#[path = "managed_ids_cost_test.rs"]
mod cost_tests;
