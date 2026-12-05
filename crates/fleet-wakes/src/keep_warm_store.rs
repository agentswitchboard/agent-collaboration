//! Stored keep-warm overrides on the organization's lent transaction. Every
//! stored value is decoded strictly: an unknown kind, a cadence on a disabled
//! row, a missing cadence on an enabled row or an out-of-bounds value is
//! corrupt, never coerced.
use crate::keep_warm::{
    KeepWarmCadence, KeepWarmOverride, KeepWarmPolicy, KeepWarmScope, KeepWarmSubject,
};
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_identity_protocol::HarnessKind;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, query_as::query_as, types::Type,
};

#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct StoredKeepWarmRow {
    pub(crate) override_id: String,
    pub(crate) scope_kind: String,
    pub(crate) scope_id: String,
    pub(crate) harness_kind: String,
    pub(crate) enabled: i64,
    pub(crate) every_minutes: Option<i64>,
    pub(crate) for_hours: Option<i64>,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

impl StoredKeepWarmRow {
    pub(crate) fn decode(self) -> Result<KeepWarmOverride, StoreFailure> {
        let scope = match self.scope_kind.as_str() {
            "org" => KeepWarmScope::Organization(self.scope_id.try_into().map_err(|_| scope_id())?),
            "workspace" => KeepWarmScope::Workspace(self.scope_id.parse().map_err(|_| scope_id())?),
            "machine" => KeepWarmScope::Machine(self.scope_id.parse().map_err(|_| scope_id())?),
            "session" => KeepWarmScope::Session(self.scope_id.try_into().map_err(|_| scope_id())?),
            _ => return Err(corrupt("keep_warm_overrides.scope_kind")),
        };
        let policy = match (self.enabled, self.every_minutes, self.for_hours) {
            (0, None, None) => KeepWarmPolicy::Disabled,
            (1, Some(minutes), Some(hours)) => KeepWarmPolicy::Enabled(
                KeepWarmCadence::new(
                    u16::try_from(minutes).map_err(|_| cadence())?,
                    u16::try_from(hours).map_err(|_| cadence())?,
                )
                .map_err(|_| cadence())?,
            ),
            _ => return Err(cadence()),
        };
        let created_at = time(&self.created_at, "keep_warm_overrides.created_at")?;
        let updated_at = time(&self.updated_at, "keep_warm_overrides.updated_at")?;
        if updated_at < created_at {
            return Err(corrupt("keep_warm_overrides.updated_at"));
        }
        Ok(KeepWarmOverride {
            override_id: self
                .override_id
                .parse()
                .map_err(|_| corrupt("keep_warm_overrides.override_id"))?,
            scope,
            harness: decode_harness(&self.harness_kind)?,
            policy,
            created_at,
            updated_at,
        })
    }
}

fn scope_id() -> StoreFailure {
    corrupt("keep_warm_overrides.scope_id")
}

fn cadence() -> StoreFailure {
    corrupt("keep_warm_overrides.every_minutes")
}

/// A stored time is valid only in Central's supported range and in the one
/// canonical text it was written in, so the update guard compares like with like.
fn time(stored: &str, column: &str) -> Result<EngineTime, StoreFailure> {
    let parsed: EngineTime = stored.parse().map_err(|_| corrupt(column))?;
    if !central_engine_model::supported_time(parsed) || format_utc_millis(parsed) != stored {
        return Err(corrupt(column));
    }
    Ok(parsed)
}

pub(crate) fn scope_kind_tag(scope: &KeepWarmScope) -> &'static str {
    match scope {
        KeepWarmScope::Organization(_) => "org",
        KeepWarmScope::Workspace(_) => "workspace",
        KeepWarmScope::Machine(_) => "machine",
        KeepWarmScope::Session(_) => "session",
    }
}

pub(crate) fn harness_tag(harness: &HarnessKind) -> &'static str {
    match harness {
        HarnessKind::Codex => "codex",
        HarnessKind::Claude => "claude",
        HarnessKind::Cursor => "cursor",
        HarnessKind::Antigravity => "antigravity",
    }
}

fn decode_harness(stored: &str) -> Result<HarnessKind, StoreFailure> {
    match stored {
        "codex" => Ok(HarnessKind::Codex),
        "claude" => Ok(HarnessKind::Claude),
        "cursor" => Ok(HarnessKind::Cursor),
        "antigravity" => Ok(HarnessKind::Antigravity),
        _ => Err(corrupt("keep_warm_overrides.harness_kind")),
    }
}

/// The stored `enabled`, `every_minutes` and `for_hours` of a policy.
fn policy_columns(policy: KeepWarmPolicy) -> (i64, Option<i64>, Option<i64>) {
    match policy {
        KeepWarmPolicy::Disabled => (0, None, None),
        KeepWarmPolicy::Enabled(cadence) => (
            1,
            Some(i64::from(cadence.every_minutes())),
            Some(i64::from(cadence.for_hours())),
        ),
    }
}

macro_rules! read_rows {
    ($file:literal $(, $input:expr)* $(,)?) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!(StoredKeepWarmRow, $file $(, $input)*);
        query_as::<_, StoredKeepWarmRow>(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $file)))$(.bind($input))*
    }};
}

macro_rules! change_rows {
    ($tx:expr, $file:literal $(, $input:expr)* $(,)?) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file!($file $(, $input)*);
        let result = query(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $file)))$(.bind($input))*
            .execute($tx.executor()).await.map_err(|_| StoreFailure::Unavailable)?;
        Transaction::rows_affected(result)
    }};
}

fn decode_all(rows: Vec<StoredKeepWarmRow>) -> Result<Vec<KeepWarmOverride>, StoreFailure> {
    rows.into_iter().map(StoredKeepWarmRow::decode).collect()
}

pub(crate) struct KeepWarmRepository<'a, Transaction> {
    pub(crate) tx: &'a mut Transaction,
}

impl<Transaction: CentralTransaction> KeepWarmRepository<'_, Transaction>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<String>: Type<Transaction::Database> + for<'q> Encode<'q, Transaction::Database>,
    i64: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<i64>: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    pub(crate) async fn find(
        &mut self,
        scope: &KeepWarmScope,
        harness: &HarnessKind,
    ) -> Result<Option<KeepWarmOverride>, StoreFailure> {
        read_rows!(
            "src/queries/read_keep_warm_override.sql",
            scope_kind_tag(scope).to_owned(),
            scope.id_text().to_owned(),
            harness_tag(harness).to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(|_| StoreFailure::Unavailable)?
        .map(StoredKeepWarmRow::decode)
        .transpose()
    }

    pub(crate) async fn insert(&mut self, row: &KeepWarmOverride) -> Result<(), StoreFailure> {
        let (enabled, every_minutes, for_hours) = policy_columns(row.policy);
        let inserted = change_rows!(
            self.tx,
            "src/queries/insert_keep_warm_override.sql",
            row.override_id.as_str().to_owned(),
            scope_kind_tag(&row.scope).to_owned(),
            row.scope.id_text().to_owned(),
            harness_tag(&row.harness).to_owned(),
            enabled,
            every_minutes,
            for_hours,
            format_utc_millis(row.created_at),
            format_utc_millis(row.updated_at)
        );
        require_one(inserted)
    }

    /// Replaces the policy of the row exactly as it was read: its policy and
    /// its update time. A row changed since then, even within the same
    /// millisecond, affects nothing and fails the transaction.
    pub(crate) async fn replace_policy(
        &mut self,
        prior: &KeepWarmOverride,
        policy: KeepWarmPolicy,
        updated_at: EngineTime,
    ) -> Result<(), StoreFailure> {
        let (enabled, every_minutes, for_hours) = policy_columns(policy);
        let (prior_enabled, prior_every_minutes, prior_for_hours) = policy_columns(prior.policy);
        let updated = change_rows!(
            self.tx,
            "src/queries/update_keep_warm_override.sql",
            enabled,
            every_minutes,
            for_hours,
            format_utc_millis(updated_at),
            prior.override_id.as_str().to_owned(),
            prior_enabled,
            prior_every_minutes,
            prior_for_hours,
            format_utc_millis(prior.updated_at)
        );
        require_one(updated)
    }

    /// How many rows the delete removed: none or one.
    pub(crate) async fn delete(
        &mut self,
        scope: &KeepWarmScope,
        harness: &HarnessKind,
    ) -> Result<u64, StoreFailure> {
        let deleted = change_rows!(
            self.tx,
            "src/queries/delete_keep_warm_override.sql",
            scope_kind_tag(scope).to_owned(),
            scope.id_text().to_owned(),
            harness_tag(harness).to_owned()
        );
        if deleted > 1 {
            return Err(corrupt("keep_warm_overrides.scope_id"));
        }
        Ok(deleted)
    }

    /// The overrides at the subject's four scopes for its harness: at most
    /// four keyed rows, whatever the table holds.
    pub(crate) async fn covering(
        &mut self,
        subject: &KeepWarmSubject,
    ) -> Result<Vec<KeepWarmOverride>, StoreFailure> {
        let rows = read_rows!(
            "src/queries/read_keep_warm_for_subject.sql",
            subject.organization.as_str().to_owned(),
            subject.workspace.as_str().to_owned(),
            subject.machine.as_str().to_owned(),
            subject.session.as_str().to_owned(),
            harness_tag(&subject.harness).to_owned()
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(|_| StoreFailure::Unavailable)?;
        decode_all(rows)
    }

    /// Up to `limit` overrides in key order, after `after` when it is given.
    pub(crate) async fn page(
        &mut self,
        after: Option<(&KeepWarmScope, &HarnessKind)>,
        limit: i64,
    ) -> Result<Vec<KeepWarmOverride>, StoreFailure> {
        let rows = read_rows!(
            "src/queries/list_keep_warm_overrides.sql",
            after.map(|(scope, _)| scope_kind_tag(scope).to_owned()),
            after.map(|(scope, _)| scope.id_text().to_owned()),
            after.map(|(_, harness)| harness_tag(harness).to_owned()),
            limit
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(|_| StoreFailure::Unavailable)?;
        decode_all(rows)
    }
}

fn require_one(rows: u64) -> Result<(), StoreFailure> {
    if rows == 1 {
        Ok(())
    } else {
        Err(StoreFailure::Unavailable)
    }
}

#[cfg(test)]
#[path = "keep_warm_store_test.rs"]
mod tests;
