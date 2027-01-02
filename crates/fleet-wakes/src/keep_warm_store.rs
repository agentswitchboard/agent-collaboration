//! Stored keep-warm overrides on the organization's lent transaction. Every
//! stored value is decoded strictly: an unknown kind, a cadence on a disabled
//! row, a missing cadence on an enabled row or an out-of-bounds value is
//! corrupt, never coerced. Harness-wide overrides live in
//! `keep_warm_overrides`, model-specific ones in `keep_warm_model_overrides`
//! and each session's own toggle in `keep_warm_session_toggles`.
use crate::keep_warm::{
    KeepWarmCadence, KeepWarmOverride, KeepWarmPolicy, KeepWarmScope, KeepWarmSubject,
};
use crate::keep_warm_model::KeepWarmModelKey;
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
    pub(crate) max_pings: Option<i64>,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

impl StoredKeepWarmRow {
    pub(crate) fn decode(self) -> Result<KeepWarmOverride, StoreFailure> {
        let table = "keep_warm_overrides";
        let policy = decode_policy(
            self.enabled,
            self.every_minutes,
            self.for_hours,
            self.max_pings,
            "keep_warm_overrides.every_minutes",
        )?;
        let (created_at, updated_at) = decode_times(&self.created_at, &self.updated_at, table)?;
        Ok(KeepWarmOverride {
            override_id: self
                .override_id
                .parse()
                .map_err(|_| corrupt("keep_warm_overrides.override_id"))?,
            scope: decode_scope(&self.scope_kind, self.scope_id, table)?,
            harness: decode_harness(&self.harness_kind, "keep_warm_overrides.harness_kind")?,
            model: None,
            policy,
            created_at,
            updated_at,
        })
    }
}

/// A stored scope of any width, its id typed for that width.
pub(crate) fn decode_scope(
    kind: &str,
    id: String,
    table: &str,
) -> Result<KeepWarmScope, StoreFailure> {
    let scope_id = || corrupt(&format!("{table}.scope_id"));
    Ok(match kind {
        "org" => KeepWarmScope::Organization(id.try_into().map_err(|_| scope_id())?),
        "workspace" => KeepWarmScope::Workspace(id.parse().map_err(|_| scope_id())?),
        "machine" => KeepWarmScope::Machine(id.parse().map_err(|_| scope_id())?),
        "session" => KeepWarmScope::Session(id.try_into().map_err(|_| scope_id())?),
        _ => return Err(corrupt(&format!("{table}.scope_kind"))),
    })
}

/// `enabled` with its cadence exactly when it is 1, inside the bounds.
pub(crate) fn decode_policy(
    enabled: i64,
    every_minutes: Option<i64>,
    for_hours: Option<i64>,
    max_pings: Option<i64>,
    column: &str,
) -> Result<KeepWarmPolicy, StoreFailure> {
    let cadence = || corrupt(column);
    match (enabled, every_minutes, for_hours, max_pings) {
        (0, None, None, None) => Ok(KeepWarmPolicy::Disabled),
        (1, Some(minutes), Some(hours), Some(pings)) => Ok(KeepWarmPolicy::Enabled(
            KeepWarmCadence::new(
                u16::try_from(minutes).map_err(|_| cadence())?,
                u16::try_from(pings).map_err(|_| cadence())?,
            )
            .and_then(|value| value.with_compat_hours(u16::try_from(hours).unwrap_or(0)))
            .map_err(|_| cadence())?,
        )),
        _ => Err(cadence()),
    }
}

/// A row's creation and update times, the update never before the creation.
pub(crate) fn decode_times(
    created_at: &str,
    updated_at: &str,
    table: &str,
) -> Result<(EngineTime, EngineTime), StoreFailure> {
    let created = time(created_at, &format!("{table}.created_at"))?;
    let updated = time(updated_at, &format!("{table}.updated_at"))?;
    if updated < created {
        return Err(corrupt(&format!("{table}.updated_at")));
    }
    Ok((created, updated))
}

/// A stored model key is valid only in its normalized form.
pub(crate) fn decode_model(stored: &str, column: &str) -> Result<KeepWarmModelKey, StoreFailure> {
    stored.parse().map_err(|_| corrupt(column))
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

pub(crate) fn decode_harness(stored: &str, column: &str) -> Result<HarnessKind, StoreFailure> {
    match stored {
        "codex" => Ok(HarnessKind::Codex),
        "claude" => Ok(HarnessKind::Claude),
        "cursor" => Ok(HarnessKind::Cursor),
        "antigravity" => Ok(HarnessKind::Antigravity),
        _ => Err(corrupt(column)),
    }
}

/// The stored `enabled`, `every_minutes` and `for_hours` of a policy.
pub(crate) fn policy_columns(
    policy: KeepWarmPolicy,
) -> (i64, Option<i64>, Option<i64>, Option<i64>) {
    match policy {
        KeepWarmPolicy::Disabled => (0, None, None, None),
        KeepWarmPolicy::Enabled(cadence) => (
            1,
            Some(i64::from(cadence.every_minutes())),
            Some(i64::from(cadence.compat_hours())),
            Some(i64::from(cadence.max_pings())),
        ),
    }
}

macro_rules! read_rows {
    ($row:ident, $file:literal $(, $input:expr)* $(,)?) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!($row, $file $(, $input)*);
        query_as::<_, $row>(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $file)))$(.bind($input))*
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

// Declared after the macros so they share them.
#[path = "keep_warm_model_store.rs"]
mod model_rows;
#[path = "keep_warm_toggle_store.rs"]
pub(crate) mod toggle_rows;

fn decode_all(rows: Vec<StoredKeepWarmRow>) -> Result<Vec<KeepWarmOverride>, StoreFailure> {
    rows.into_iter().map(StoredKeepWarmRow::decode).collect()
}

/// Where one override is stored: its scope, harness and model, if any.
#[derive(Clone, Copy)]
pub(crate) struct KeepWarmKey<'a> {
    pub(crate) scope: &'a KeepWarmScope,
    pub(crate) harness: &'a HarnessKind,
    pub(crate) model: Option<&'a KeepWarmModelKey>,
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
        key: KeepWarmKey<'_>,
    ) -> Result<Option<KeepWarmOverride>, StoreFailure> {
        if let Some(model) = key.model {
            return self.find_model(key.scope, key.harness, model).await;
        }
        read_rows!(
            StoredKeepWarmRow,
            "src/queries/read_keep_warm_override.sql",
            scope_kind_tag(key.scope).to_owned(),
            key.scope.id_text().to_owned(),
            harness_tag(key.harness).to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(|_| StoreFailure::Unavailable)?
        .map(StoredKeepWarmRow::decode)
        .transpose()
    }

    pub(crate) async fn insert(&mut self, row: &KeepWarmOverride) -> Result<(), StoreFailure> {
        if let Some(model) = &row.model {
            return self.insert_model(row, model).await;
        }
        let (enabled, every_minutes, for_hours, max_pings) = policy_columns(row.policy);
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
            max_pings,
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
        if prior.model.is_some() {
            return self.replace_model_policy(prior, policy, updated_at).await;
        }
        let (enabled, every_minutes, for_hours, max_pings) = policy_columns(policy);
        let (prior_enabled, prior_every_minutes, prior_for_hours, prior_max_pings) =
            policy_columns(prior.policy);
        let updated = change_rows!(
            self.tx,
            "src/queries/update_keep_warm_override.sql",
            enabled,
            every_minutes,
            for_hours,
            max_pings,
            format_utc_millis(updated_at),
            prior.override_id.as_str().to_owned(),
            prior_enabled,
            prior_every_minutes,
            prior_for_hours,
            prior_max_pings,
            format_utc_millis(prior.updated_at)
        );
        require_one(updated)
    }

    /// How many rows the delete removed: none or one.
    pub(crate) async fn delete(&mut self, key: KeepWarmKey<'_>) -> Result<u64, StoreFailure> {
        if let Some(model) = key.model {
            return self.delete_model(key.scope, key.harness, model).await;
        }
        let deleted = change_rows!(
            self.tx,
            "src/queries/delete_keep_warm_override.sql",
            scope_kind_tag(key.scope).to_owned(),
            key.scope.id_text().to_owned(),
            harness_tag(key.harness).to_owned()
        );
        if deleted > 1 {
            return Err(corrupt("keep_warm_overrides.scope_id"));
        }
        Ok(deleted)
    }

    /// The overrides at the subject's scopes for its harness: at most four
    /// harness-wide keyed rows, and, when the subject names its model, at most
    /// three model-specific keyed rows, whatever the tables hold.
    pub(crate) async fn covering(
        &mut self,
        subject: &KeepWarmSubject,
    ) -> Result<Vec<KeepWarmOverride>, StoreFailure> {
        let rows = read_rows!(
            StoredKeepWarmRow,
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
        let mut covering = decode_all(rows)?;
        if let Some(model) = &subject.model {
            covering.extend(self.covering_model(subject, model).await?);
        }
        Ok(covering)
    }
}

pub(crate) fn require_one(rows: u64) -> Result<(), StoreFailure> {
    if rows == 1 {
        Ok(())
    } else {
        Err(StoreFailure::Unavailable)
    }
}

#[cfg(test)]
#[path = "keep_warm_store_test.rs"]
mod tests;
