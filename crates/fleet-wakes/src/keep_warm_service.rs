//! Central's keep-warm overrides and session toggles, applied inside the
//! organization's lent transaction on either host. Ids and times come from the
//! caller's injected context; the organization comes from the transaction itself.
use crate::keep_warm::{
    EffectiveKeepWarm, KeepWarmOverride, KeepWarmOverrideId, KeepWarmPolicy, KeepWarmScope,
    KeepWarmSessionToggle, KeepWarmSubject, resolve_keep_warm,
};
use crate::keep_warm_model::KeepWarmModelKey;
use crate::keep_warm_store::{KeepWarmKey, KeepWarmRepository};
use central_engine_model::{Context, EngineTime, supported_time};
use central_storage::StoreFailure;
use fleet_identity_protocol::HarnessKind;
use fleet_lent_transaction::OrganizationTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::CentralSessionId;

/// The most overrides one list page returns.
pub const KEEP_WARM_PAGE_MAX: u16 = 100;

/// Set the policy for one scope and harness, for every model or for one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeepWarmChange {
    pub scope: KeepWarmScope,
    pub harness: HarnessKind,
    pub model: Option<KeepWarmModelKey>,
    pub policy: KeepWarmPolicy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeepWarmCleared {
    Cleared,
    NotFound,
}

/// Where a list page starts: just after this scope, harness and model.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeepWarmOverrideKey {
    pub scope: KeepWarmScope,
    pub harness: HarnessKind,
    pub model: Option<KeepWarmModelKey>,
}

/// A page size from 1 to [`KEEP_WARM_PAGE_MAX`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeepWarmPageSize(u16);

impl TryFrom<u16> for KeepWarmPageSize {
    type Error = KeepWarmServiceError;

    fn try_from(size: u16) -> Result<Self, Self::Error> {
        if (1..=KEEP_WARM_PAGE_MAX).contains(&size) {
            Ok(Self(size))
        } else {
            Err(KeepWarmServiceError::InvalidPageSize)
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeepWarmOverridePage {
    pub overrides: Vec<KeepWarmOverride>,
    pub next: Option<KeepWarmOverrideKey>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeepWarmServiceError {
    Store(StoreFailure),
    /// The scope or subject names an organization other than the transaction's.
    WrongOrganization,
    /// The injected id source did not mint a UUIDv7.
    InvalidIdentifier,
    InvalidPageSize,
    /// The injected clock reads outside the range Central can store and schedule.
    TimeOutOfRange,
    /// A model-specific override names a session scope; model overrides
    /// exist only at the organization, a workspace or a machine.
    ModelOverrideAtSessionScope,
}

impl From<StoreFailure> for KeepWarmServiceError {
    fn from(failure: StoreFailure) -> Self {
        Self::Store(failure)
    }
}

pub struct KeepWarmService<'a, Transaction> {
    repository: KeepWarmRepository<'a, Transaction>,
}

impl<Transaction: OrganizationTransaction> KeepWarmService<'_, Transaction>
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
    pub fn in_transaction(transaction: &mut Transaction) -> KeepWarmService<'_, Transaction> {
        KeepWarmService {
            repository: KeepWarmRepository { tx: transaction },
        }
    }

    /// Sets the override for one scope, harness and model. A new override
    /// gets a fresh UUIDv7; an existing one keeps its id and creation time.
    pub async fn set_override(
        &mut self,
        change: KeepWarmChange,
        context: &mut Context<'_>,
    ) -> Result<KeepWarmOverride, KeepWarmServiceError> {
        self.require_overridable(&change.scope, change.model.as_ref())?;
        if !supported_time(context.now) {
            return Err(KeepWarmServiceError::TimeOutOfRange);
        }
        let key = KeepWarmKey {
            scope: &change.scope,
            harness: &change.harness,
            model: change.model.as_ref(),
        };
        if let Some(prior) = self.repository.find(key).await? {
            // A wall clock that steps back never moves the row's history backward.
            let updated_at = context.now.max(prior.updated_at).max(prior.created_at);
            self.repository
                .replace_policy(&prior, change.policy, updated_at)
                .await?;
            return Ok(KeepWarmOverride {
                policy: change.policy,
                updated_at,
                ..prior
            });
        }
        let override_id = KeepWarmOverrideId::try_from(context.ids.next_id())
            .map_err(|_| KeepWarmServiceError::InvalidIdentifier)?;
        let row = KeepWarmOverride {
            override_id,
            scope: change.scope,
            harness: change.harness,
            model: change.model,
            policy: change.policy,
            created_at: context.now,
            updated_at: context.now,
        };
        self.repository.insert(&row).await?;
        Ok(row)
    }

    /// Removes the override for one scope, harness and model, if there is one.
    pub async fn clear_override(
        &mut self,
        scope: &KeepWarmScope,
        harness: &HarnessKind,
        model: Option<&KeepWarmModelKey>,
    ) -> Result<KeepWarmCleared, KeepWarmServiceError> {
        self.require_overridable(scope, model)?;
        let key = KeepWarmKey {
            scope,
            harness,
            model,
        };
        Ok(match self.repository.delete(key).await? {
            0 => KeepWarmCleared::NotFound,
            _ => KeepWarmCleared::Cleared,
        })
    }

    /// Turns the session's own keep-warm on or off. The inherited policy and
    /// every override stay as they are; the first toggle creates the row and
    /// later ones keep its creation time. `now` is the caller's injected clock.
    pub async fn set_session_toggle(
        &mut self,
        session: &CentralSessionId,
        enabled: bool,
        now: EngineTime,
    ) -> Result<KeepWarmSessionToggle, KeepWarmServiceError> {
        if !supported_time(now) {
            return Err(KeepWarmServiceError::TimeOutOfRange);
        }
        if let Some(prior) = self.repository.find_toggle(session).await? {
            let updated_at = now.max(prior.updated_at).max(prior.created_at);
            self.repository
                .replace_toggle(&prior, enabled, updated_at)
                .await?;
            return Ok(KeepWarmSessionToggle {
                enabled,
                updated_at,
                ..prior
            });
        }
        let row = KeepWarmSessionToggle {
            session: session.clone(),
            enabled,
            created_at: now,
            updated_at: now,
        };
        self.repository.insert_toggle(&row).await?;
        Ok(row)
    }

    /// The policy that applies to the subject now, from at most seven keyed
    /// override reads and the session's toggle, and where it came from.
    pub async fn resolve_effective(
        &mut self,
        subject: &KeepWarmSubject,
    ) -> Result<EffectiveKeepWarm, KeepWarmServiceError> {
        if &subject.organization != self.repository.tx.organization_id() {
            return Err(KeepWarmServiceError::WrongOrganization);
        }
        let candidates = self.repository.covering(subject).await?;
        let toggle_enabled = self
            .repository
            .find_toggle(&subject.session)
            .await?
            .is_none_or(|toggle| toggle.enabled);
        resolve_keep_warm(subject, &candidates, toggle_enabled).map_err(|conflict| {
            let table = if conflict.model_specific {
                "keep_warm_model_overrides.scope_id"
            } else {
                "keep_warm_overrides.scope_id"
            };
            corrupt(table).into()
        })
    }

    /// Overrides of both kinds in scope-kind, scope-id, harness and model
    /// order (harness-wide first), one page at a time.
    pub async fn list_overrides(
        &mut self,
        after: Option<&KeepWarmOverrideKey>,
        size: KeepWarmPageSize,
    ) -> Result<KeepWarmOverridePage, KeepWarmServiceError> {
        let mut overrides = self
            .repository
            .page(
                after.map(|key| (&key.scope, &key.harness, key.model.as_ref())),
                i64::from(size.0) + 1,
            )
            .await?;
        let next = if overrides.len() > usize::from(size.0) {
            overrides.truncate(usize::from(size.0));
            overrides.last().map(|last| KeepWarmOverrideKey {
                scope: last.scope.clone(),
                harness: last.harness.clone(),
                model: last.model.clone(),
            })
        } else {
            None
        };
        Ok(KeepWarmOverridePage { overrides, next })
    }

    fn require_overridable(
        &self,
        scope: &KeepWarmScope,
        model: Option<&KeepWarmModelKey>,
    ) -> Result<(), KeepWarmServiceError> {
        match scope {
            KeepWarmScope::Organization(organization)
                if organization != self.repository.tx.organization_id() =>
            {
                Err(KeepWarmServiceError::WrongOrganization)
            }
            KeepWarmScope::Session(_) if model.is_some() => {
                Err(KeepWarmServiceError::ModelOverrideAtSessionScope)
            }
            KeepWarmScope::Organization(_)
            | KeepWarmScope::Workspace(_)
            | KeepWarmScope::Machine(_)
            | KeepWarmScope::Session(_) => Ok(()),
        }
    }
}

#[cfg(test)]
#[path = "keep_warm_service_test.rs"]
mod tests;
