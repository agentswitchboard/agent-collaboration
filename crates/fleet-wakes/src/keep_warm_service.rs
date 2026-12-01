//! Central's keep-warm overrides, applied inside the organization's lent
//! transaction on either host. Ids and times come from the caller's injected
//! context; the organization comes from the transaction itself.
use crate::keep_warm::{
    EffectiveKeepWarm, KeepWarmOverride, KeepWarmOverrideId, KeepWarmPolicy, KeepWarmScope,
    KeepWarmSubject, resolve_keep_warm,
};
use crate::keep_warm_store::KeepWarmRepository;
use central_engine_model::{Context, supported_time};
use central_storage::StoreFailure;
use fleet_identity_protocol::HarnessKind;
use fleet_lent_transaction::OrganizationTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};

/// The most overrides one list page returns.
pub const KEEP_WARM_PAGE_MAX: u16 = 100;

/// Set the policy for one scope and harness.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeepWarmChange {
    pub scope: KeepWarmScope,
    pub harness: HarnessKind,
    pub policy: KeepWarmPolicy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeepWarmCleared {
    Cleared,
    NotFound,
}

/// Where a list page starts: just after this scope and harness.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeepWarmOverrideKey {
    pub scope: KeepWarmScope,
    pub harness: HarnessKind,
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

    /// Sets the override for one scope and harness. A new override gets a
    /// fresh UUIDv7; an existing one keeps its id and creation time.
    pub async fn set_override(
        &mut self,
        change: KeepWarmChange,
        context: &mut Context<'_>,
    ) -> Result<KeepWarmOverride, KeepWarmServiceError> {
        self.require_own_scope(&change.scope)?;
        if !supported_time(context.now) {
            return Err(KeepWarmServiceError::TimeOutOfRange);
        }
        if let Some(prior) = self.repository.find(&change.scope, &change.harness).await? {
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
            policy: change.policy,
            created_at: context.now,
            updated_at: context.now,
        };
        self.repository.insert(&row).await?;
        Ok(row)
    }

    /// Removes the override for one scope and harness, if there is one.
    pub async fn clear_override(
        &mut self,
        scope: &KeepWarmScope,
        harness: &HarnessKind,
    ) -> Result<KeepWarmCleared, KeepWarmServiceError> {
        self.require_own_scope(scope)?;
        Ok(match self.repository.delete(scope, harness).await? {
            0 => KeepWarmCleared::NotFound,
            _ => KeepWarmCleared::Cleared,
        })
    }

    /// The policy that applies to the subject now, from at most four keyed
    /// reads, and where it came from.
    pub async fn resolve_effective(
        &mut self,
        subject: &KeepWarmSubject,
    ) -> Result<EffectiveKeepWarm, KeepWarmServiceError> {
        if &subject.organization != self.repository.tx.organization_id() {
            return Err(KeepWarmServiceError::WrongOrganization);
        }
        let candidates = self.repository.covering(subject).await?;
        resolve_keep_warm(subject, &candidates)
            .map_err(|_| corrupt("keep_warm_overrides.scope_id").into())
    }

    /// Overrides in scope-kind, scope-id and harness order, one page at a time.
    pub async fn list_overrides(
        &mut self,
        after: Option<&KeepWarmOverrideKey>,
        size: KeepWarmPageSize,
    ) -> Result<KeepWarmOverridePage, KeepWarmServiceError> {
        let mut overrides = self
            .repository
            .page(
                after.map(|key| (&key.scope, &key.harness)),
                i64::from(size.0) + 1,
            )
            .await?;
        let next = if overrides.len() > usize::from(size.0) {
            overrides.truncate(usize::from(size.0));
            overrides.last().map(|last| KeepWarmOverrideKey {
                scope: last.scope.clone(),
                harness: last.harness.clone(),
            })
        } else {
            None
        };
        Ok(KeepWarmOverridePage { overrides, next })
    }

    fn require_own_scope(&self, scope: &KeepWarmScope) -> Result<(), KeepWarmServiceError> {
        match scope {
            KeepWarmScope::Organization(organization)
                if organization != self.repository.tx.organization_id() =>
            {
                Err(KeepWarmServiceError::WrongOrganization)
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
#[path = "keep_warm_service_test.rs"]
mod tests;
