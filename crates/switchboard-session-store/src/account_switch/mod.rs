//! Compare-and-set checkpoints and idempotent terminal replies in provider-operations.sqlite.
use crate::{ProviderOperationStore, ProviderOperationStoreError as Error};
use sha2::{Digest, Sha512};
use sqlite_storage_maintenance::TransactionStart;
use sqlx::Row;
use switchboard_session_account_switch::machine::{SwitchRequest, SwitchState};
use switchboard_session_payloads::session_account::{
    AccountSwitchRefusalCode as Code, AccountSwitchTiming, SessionAccountSwitchOutcome as Outcome,
};
use workspace_ids::RequestId;

pub use switchboard_session_account_switch::ports::SwitchAddress;
mod ports;

#[cfg(test)]
#[path = "switch_cost_test.rs"]
mod switch_cost_test;

fn request_digest(target: Option<&str>, timing: AccountSwitchTiming) -> Result<String, Error> {
    let bytes = serde_json::to_vec(&(target, timing)).map_err(|_| Error::InvalidRecord)?;
    Ok(format!("{:x}", Sha512::digest(bytes)))
}

fn phase_text(state: &SwitchState) -> Result<String, Error> {
    let (_, phase) = state.active().ok_or(Error::InvalidRecord)?;
    serde_json::to_value(phase)
        .map_err(|_| Error::InvalidRecord)?
        .as_str()
        .map(str::to_owned)
        .ok_or(Error::InvalidRecord)
}

impl ProviderOperationStore {
    pub async fn wait_for_account(
        store: &tokio::sync::Mutex<Self>,
        target: &collaboration_protocol::SessionRef,
    ) -> Result<(), Error> {
        let service = String::from(target.endpoint.service_id.clone());
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        if !matches!(
            endpoint.as_str(),
            "claude-local" | "antigravity-local" | "codex-local"
        ) {
            return Ok(());
        }
        let session = String::from(target.session_id.clone());
        loop {
            let mut writer = store.lock().await;
            let mut changes = writer.subscribe_commits();
            let held:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_session_records
                WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
                AND (switch_id IS NOT NULL OR switch_phase IS NOT NULL OR switch_payload_json IS NOT NULL))")
                .bind(&service).bind(&endpoint).bind(&session).fetch_one(writer.connection_mut().await?).await?;
            drop(writer);
            if !held {
                return Ok(());
            }
            changes
                .changed()
                .await
                .map_err(|_| Error::TransitionConflict)?;
        }
    }
    pub async fn active_account_switches(
        &mut self,
    ) -> Result<Vec<(String, String, String)>, Error> {
        Ok(sqlx::query_as("SELECT target_service_id,target_endpoint_id,target_session_id FROM provider_session_records WHERE switch_id IS NOT NULL")
            .fetch_all(self.connection_mut().await?).await?)
    }

    pub async fn account_switch_pin(
        &mut self,
        address: &SwitchAddress<'_>,
    ) -> Result<Option<uuid::Uuid>, Error> {
        let row: Option<String> = sqlx::query_scalar(
            "SELECT antigravity_account_id FROM provider_session_records
            WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?",
        )
        .bind(address.service)
        .bind(address.endpoint)
        .bind(address.session)
        .fetch_one(self.connection_mut().await?)
        .await?;
        Ok(switchboard_session_store_contracts::decode_pin(row)?)
    }

    pub async fn save_switch_refusal(
        &mut self,
        key: &str,
        request_id: &RequestId,
        (target, timing): (Option<&str>, AccountSwitchTiming),
        receipt_id: &RequestId,
        code: Code,
        at_ms: i64,
    ) -> Result<(), Error> {
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        sqlx::query("INSERT INTO session_account_switch_receipts
            (receipt_id,session_key,request_id,request_digest_sha512,outcome_json,created_at,updated_at)
            VALUES(?,?,?,?,?,?,?)")
            .bind(receipt_id.as_str()).bind(key).bind(request_id.as_str())
            .bind(request_digest(target,timing)?)
            .bind(serde_json::to_string(&Outcome::Refused{code}).map_err(|_|Error::InvalidRecord)?)
            .bind(at_ms).bind(at_ms).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn account_switch_receipt(
        &mut self,
        key: &str,
        request_id: &RequestId,
        target: Option<&str>,
        timing: AccountSwitchTiming,
    ) -> Result<Option<Outcome>, Error> {
        let row = sqlx::query(
            "SELECT request_digest_sha512,outcome_json FROM session_account_switch_receipts
            WHERE session_key=? AND request_id=?",
        )
        .bind(key)
        .bind(request_id.as_str())
        .fetch_optional(self.connection_mut().await?)
        .await?;
        let Some(row) = row else { return Ok(None) };
        if row.try_get::<String, _>(0)? != request_digest(target, timing)? {
            return Ok(Some(Outcome::Refused {
                code: Code::RequestIdConflict,
            }));
        }
        let outcome = serde_json::from_str(&row.try_get::<String, _>(1)?)
            .map_err(|_| Error::InvalidRecord)?;
        if matches!(
            outcome,
            Outcome::Accepted { .. } | Outcome::RollbackPending { .. }
        ) {
            return Err(Error::InvalidRecord);
        }
        Ok(Some(outcome))
    }

    pub async fn account_switch_state(
        &mut self,
        address: &SwitchAddress<'_>,
    ) -> Result<SwitchState, Error> {
        let row=sqlx::query("SELECT switch_id,switch_phase,switch_target_profile_id,switch_payload_json
            FROM provider_session_records WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?")
            .bind(address.service).bind(address.endpoint).bind(address.session)
            .fetch_optional(self.connection_mut().await?).await?.ok_or(Error::NotFound)?;
        let id: Option<String> = row.try_get(0)?;
        let phase: Option<String> = row.try_get(1)?;
        let target: Option<String> = row.try_get(2)?;
        let payload: Option<String> = row.try_get(3)?;
        match (id, phase, target, payload) {
            (None, None, None, None) => Ok(SwitchState::Idle),
            (Some(id), Some(phase), Some(target), Some(payload)) => {
                let state: SwitchState =
                    serde_json::from_str(&payload).map_err(|_| Error::InvalidRecord)?;
                let (request, _) = state.active().ok_or(Error::InvalidRecord)?;
                if id != request.switch_id.as_str()
                    || target != request.to
                    || phase != phase_text(&state)?
                {
                    return Err(Error::InvalidRecord);
                }
                Ok(state)
            }
            _ => Err(Error::InvalidRecord),
        }
    }

    pub async fn persist_account_switch(
        &mut self,
        address: &SwitchAddress<'_>,
        previous: &SwitchState,
        next: &SwitchState,
        at_ms: i64,
    ) -> Result<(), Error> {
        let (request, _) = next.active().ok_or(Error::InvalidRecord)?;
        let expected = previous.active().map(|(r, _)| r.switch_id.as_str());
        let phase = previous
            .active()
            .map(|_| phase_text(previous))
            .transpose()?;
        let payload = serde_json::to_string(next).map_err(|_| Error::InvalidRecord)?;
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        let changed = sqlx::query(
            "UPDATE provider_session_records SET switch_id=?,switch_phase=?,
            switch_target_profile_id=?,switch_payload_json=?,updated_at_ms=MAX(updated_at_ms,?)
            WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
            AND switch_id IS ? AND switch_phase IS ?",
        )
        .bind(request.switch_id.as_str())
        .bind(phase_text(next)?)
        .bind(&request.to)
        .bind(payload)
        .bind(at_ms)
        .bind(address.service)
        .bind(address.endpoint)
        .bind(address.session)
        .bind(expected)
        .bind(phase)
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(Error::TransitionConflict);
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn rebind_antigravity_pin(
        &mut self,
        address: &SwitchAddress<'_>,
        switch_id: &RequestId,
        from: uuid::Uuid,
        to: uuid::Uuid,
        at_ms: i64,
    ) -> Result<(), Error> {
        if !switchboard_session_store_contracts::valid_pin(from)
            || !switchboard_session_store_contracts::valid_pin(to)
        {
            return Err(Error::InvalidIdentity);
        }
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        let changed=sqlx::query("UPDATE provider_session_records SET antigravity_account_id=?,updated_at_ms=MAX(updated_at_ms,?)
            WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
            AND switch_id=? AND antigravity_account_id IN (?,?)")
            .bind(to.to_string()).bind(at_ms).bind(address.service).bind(address.endpoint).bind(address.session)
            .bind(switch_id.as_str()).bind(from.to_string()).bind(to.to_string()).execute(&mut *tx).await?;
        if changed.rows_affected() != 1 {
            return Err(Error::TransitionConflict);
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn atomic_commit_receipt_and_clear_switch(
        &mut self,
        address: &SwitchAddress<'_>,
        request: &SwitchRequest,
        receipt_id: &RequestId,
        outcome: &Outcome,
        at_ms: i64,
    ) -> Result<(), Error> {
        if matches!(
            outcome,
            Outcome::Accepted { .. } | Outcome::RollbackPending { .. }
        ) {
            return Err(Error::InvalidRecord);
        }
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        let changed = sqlx::query(
            "UPDATE provider_session_records SET switch_id=NULL,switch_phase=NULL,
            switch_target_profile_id=NULL,switch_continuation_op_id=NULL,switch_payload_json=NULL,
            updated_at_ms=MAX(updated_at_ms,?) WHERE target_service_id=? AND target_endpoint_id=?
            AND target_session_id=? AND switch_id=?",
        )
        .bind(at_ms)
        .bind(address.service)
        .bind(address.endpoint)
        .bind(address.session)
        .bind(request.switch_id.as_str())
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(Error::TransitionConflict);
        }
        sqlx::query("INSERT INTO session_account_switch_receipts
            (receipt_id,session_key,request_id,request_digest_sha512,outcome_json,created_at,updated_at)
            VALUES(?,?,?,?,?,?,?)")
            .bind(receipt_id.as_str()).bind(address.session_key).bind(request.request_id.as_str())
            .bind(request_digest(Some(&request.to),request.timing)?)
            .bind(serde_json::to_string(outcome).map_err(|_|Error::InvalidRecord)?)
            .bind(at_ms).bind(at_ms).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}
