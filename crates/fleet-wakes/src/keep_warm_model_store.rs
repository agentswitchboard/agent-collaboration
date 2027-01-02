//! Model-specific keep-warm overrides in `keep_warm_model_overrides`, and the
//! one listing that walks them with the harness-wide overrides in key order.
//! A model-specific row exists only at the organization, a workspace or a
//! machine; a stored `session` row is corrupt.
use super::{
    KeepWarmRepository, StoredKeepWarmRow, decode_harness, decode_model, decode_policy,
    decode_scope, decode_times, harness_tag, policy_columns, require_one, scope_kind_tag,
};
use crate::keep_warm::{KeepWarmOverride, KeepWarmPolicy, KeepWarmScope, KeepWarmSubject};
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

const TABLE: &str = "keep_warm_model_overrides";

#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct StoredKeepWarmModelRow {
    pub(crate) override_id: String,
    pub(crate) scope_kind: String,
    pub(crate) scope_id: String,
    pub(crate) harness_kind: String,
    pub(crate) model_key: String,
    pub(crate) enabled: i64,
    pub(crate) every_minutes: Option<i64>,
    pub(crate) for_hours: Option<i64>,
    pub(crate) max_pings: Option<i64>,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

impl StoredKeepWarmModelRow {
    pub(crate) fn decode(self) -> Result<KeepWarmOverride, StoreFailure> {
        let scope = decode_scope(&self.scope_kind, self.scope_id, TABLE)?;
        if matches!(scope, KeepWarmScope::Session(_)) {
            return Err(corrupt("keep_warm_model_overrides.scope_kind"));
        }
        let policy = decode_policy(
            self.enabled,
            self.every_minutes,
            self.for_hours,
            self.max_pings,
            "keep_warm_model_overrides.every_minutes",
        )?;
        let (created_at, updated_at) = decode_times(&self.created_at, &self.updated_at, TABLE)?;
        Ok(KeepWarmOverride {
            override_id: self
                .override_id
                .parse()
                .map_err(|_| corrupt("keep_warm_model_overrides.override_id"))?,
            scope,
            harness: decode_harness(&self.harness_kind, "keep_warm_model_overrides.harness_kind")?,
            model: Some(decode_model(
                &self.model_key,
                "keep_warm_model_overrides.model_key",
            )?),
            policy,
            created_at,
            updated_at,
        })
    }
}

/// One row of the combined listing: a harness-wide row carries
/// `model_specific` 0 and an empty `model_key`, a model-specific row 1 and
/// its key.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct StoredKeepWarmListedRow {
    pub(crate) override_id: String,
    pub(crate) scope_kind: String,
    pub(crate) scope_id: String,
    pub(crate) harness_kind: String,
    #[sqlx(rename = "model_specific!: i64")]
    pub(crate) model_specific: i64,
    pub(crate) model_key: String,
    pub(crate) enabled: i64,
    pub(crate) every_minutes: Option<i64>,
    pub(crate) for_hours: Option<i64>,
    pub(crate) max_pings: Option<i64>,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

impl StoredKeepWarmListedRow {
    fn decode(self) -> Result<KeepWarmOverride, StoreFailure> {
        match self.model_specific {
            0 if self.model_key.is_empty() => StoredKeepWarmRow {
                override_id: self.override_id,
                scope_kind: self.scope_kind,
                scope_id: self.scope_id,
                harness_kind: self.harness_kind,
                enabled: self.enabled,
                every_minutes: self.every_minutes,
                for_hours: self.for_hours,
                max_pings: self.max_pings,
                created_at: self.created_at,
                updated_at: self.updated_at,
            }
            .decode(),
            1 => StoredKeepWarmModelRow {
                override_id: self.override_id,
                scope_kind: self.scope_kind,
                scope_id: self.scope_id,
                harness_kind: self.harness_kind,
                model_key: self.model_key,
                enabled: self.enabled,
                every_minutes: self.every_minutes,
                for_hours: self.for_hours,
                max_pings: self.max_pings,
                created_at: self.created_at,
                updated_at: self.updated_at,
            }
            .decode(),
            _ => Err(corrupt("keep_warm_overrides.model_key")),
        }
    }
}

/// Where a list page starts: just after this scope, harness and model.
pub(crate) type ListAfter<'a> = (
    &'a KeepWarmScope,
    &'a HarnessKind,
    Option<&'a KeepWarmModelKey>,
);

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
    pub(super) async fn find_model(
        &mut self,
        scope: &KeepWarmScope,
        harness: &HarnessKind,
        model: &KeepWarmModelKey,
    ) -> Result<Option<KeepWarmOverride>, StoreFailure> {
        read_rows!(
            StoredKeepWarmModelRow,
            "src/queries/read_keep_warm_model_override.sql",
            scope_kind_tag(scope).to_owned(),
            scope.id_text().to_owned(),
            harness_tag(harness).to_owned(),
            model.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(|_| StoreFailure::Unavailable)?
        .map(StoredKeepWarmModelRow::decode)
        .transpose()
    }

    pub(super) async fn insert_model(
        &mut self,
        row: &KeepWarmOverride,
        model: &KeepWarmModelKey,
    ) -> Result<(), StoreFailure> {
        let (enabled, every_minutes, for_hours, max_pings) = policy_columns(row.policy);
        let inserted = change_rows!(
            self.tx,
            "src/queries/insert_keep_warm_model_override.sql",
            row.override_id.as_str().to_owned(),
            scope_kind_tag(&row.scope).to_owned(),
            row.scope.id_text().to_owned(),
            harness_tag(&row.harness).to_owned(),
            model.as_str().to_owned(),
            enabled,
            every_minutes,
            for_hours,
            max_pings,
            format_utc_millis(row.created_at),
            format_utc_millis(row.updated_at)
        );
        require_one(inserted)
    }

    /// Replaces the policy of the model row exactly as it was read, like the
    /// harness-wide replacement.
    pub(super) async fn replace_model_policy(
        &mut self,
        prior: &KeepWarmOverride,
        policy: KeepWarmPolicy,
        updated_at: EngineTime,
    ) -> Result<(), StoreFailure> {
        let (enabled, every_minutes, for_hours, max_pings) = policy_columns(policy);
        let (prior_enabled, prior_every_minutes, prior_for_hours, prior_max_pings) =
            policy_columns(prior.policy);
        let updated = change_rows!(
            self.tx,
            "src/queries/update_keep_warm_model_override.sql",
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

    pub(super) async fn delete_model(
        &mut self,
        scope: &KeepWarmScope,
        harness: &HarnessKind,
        model: &KeepWarmModelKey,
    ) -> Result<u64, StoreFailure> {
        let deleted = change_rows!(
            self.tx,
            "src/queries/delete_keep_warm_model_override.sql",
            scope_kind_tag(scope).to_owned(),
            scope.id_text().to_owned(),
            harness_tag(harness).to_owned(),
            model.as_str().to_owned()
        );
        if deleted > 1 {
            return Err(corrupt("keep_warm_model_overrides.scope_id"));
        }
        Ok(deleted)
    }

    /// The subject's model-specific overrides: at most three keyed rows.
    pub(super) async fn covering_model(
        &mut self,
        subject: &KeepWarmSubject,
        model: &KeepWarmModelKey,
    ) -> Result<Vec<KeepWarmOverride>, StoreFailure> {
        read_rows!(
            StoredKeepWarmModelRow,
            "src/queries/read_keep_warm_model_for_subject.sql",
            subject.organization.as_str().to_owned(),
            subject.workspace.as_str().to_owned(),
            subject.machine.as_str().to_owned(),
            harness_tag(&subject.harness).to_owned(),
            model.as_str().to_owned()
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(|_| StoreFailure::Unavailable)?
        .into_iter()
        .map(StoredKeepWarmModelRow::decode)
        .collect()
    }

    /// Up to `limit` overrides of both kinds in key order (scope kind, scope
    /// id, harness, then model with harness-wide first), after `after`.
    pub(crate) async fn page(
        &mut self,
        after: Option<ListAfter<'_>>,
        limit: i64,
    ) -> Result<Vec<KeepWarmOverride>, StoreFailure> {
        read_rows!(
            StoredKeepWarmListedRow,
            "src/queries/list_keep_warm_overrides.sql",
            after.map(|(scope, _, _)| scope_kind_tag(scope).to_owned()),
            after.map(|(scope, _, _)| scope.id_text().to_owned()),
            after.map(|(_, harness, _)| harness_tag(harness).to_owned()),
            after
                .map(|(_, _, model)| model.map_or_else(String::new, |key| key.as_str().to_owned())),
            limit
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(|_| StoreFailure::Unavailable)?
        .into_iter()
        .map(StoredKeepWarmListedRow::decode)
        .collect()
    }
}
