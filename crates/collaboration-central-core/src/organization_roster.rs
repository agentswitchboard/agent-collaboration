//! Append-only membership in Central's global fleet registry.
use crate::kek_ledger::{StatementStore, decode_text_col, format_rfc3339_millis, sql_u32};
use central_link_protocol::organization_roster_rpc::{
    OrganizationRosterCursor, OrganizationRosterPageLimit, OrganizationRosterReply,
    OrganizationRosterRequest,
};
use central_storage::{
    AlarmUpdate, BatchOutcome, CorruptReason, GuardedStatement, RowExpectation, SqlValue,
    Statement, StatementBatch, StoreFailure,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::Clock;
pub use fleet_signin::OrganizationRosterRecorder;
use std::future::Future;

#[derive(Debug, thiserror::Error)]
pub enum OrganizationRosterError {
    #[error("invalid roster cursor")]
    InvalidCursor,
    #[error(transparent)]
    Store(#[from] StoreFailure),
}

pub struct OrganizationRosterPage {
    pub organization_ids: Vec<OrganizationId>,
    pub next_cursor: Option<OrganizationRosterCursor>,
}

/// Custody only needs membership, never the inventory.
pub trait OrganizationRosterPort: Send + Sync {
    fn organization_exists(
        &self,
        id: &OrganizationId,
    ) -> impl Future<Output = Result<bool, OrganizationRosterError>> + Send;
}

pub struct OrganizationRosterStore<'a, S, C> {
    store: &'a S,
    clock: &'a C,
}
impl<'a, S: StatementStore, C: Clock> OrganizationRosterStore<'a, S, C> {
    pub const fn new(store: &'a S, clock: &'a C) -> Self {
        Self { store, clock }
    }

    pub async fn record_provisioned_organization(
        &self,
        id: &OrganizationId,
    ) -> Result<(), OrganizationRosterError> {
        let timestamp = SqlValue::Text(format_rfc3339_millis(self.clock.now().unix_millis())?);
        let statement = Statement {
            sql: "INSERT OR IGNORE INTO organization_roster (id, created_at, updated_at) VALUES (?, ?, ?)",
            args: vec![
                SqlValue::Text(id.as_str().to_owned()),
                timestamp.clone(),
                timestamp,
            ],
        };
        let outcome = self
            .store
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement,
                    expect: RowExpectation::Any,
                }],
                alarm: AlarmUpdate::Unchanged,
            })
            .await?;
        match outcome {
            BatchOutcome::Applied { .. } => Ok(()),
            _ => Err(StoreFailure::Unavailable.into()),
        }
    }

    pub async fn organization_exists(
        &self,
        id: &OrganizationId,
    ) -> Result<bool, OrganizationRosterError> {
        let result = self
            .store
            .read(Statement {
                sql: "SELECT 1 FROM organization_roster WHERE id = ? LIMIT 1",
                args: vec![SqlValue::Text(id.as_str().to_owned())],
            })
            .await?;
        Ok(!result.rows.is_empty())
    }

    pub async fn list_organization_ids_page(
        &self,
        cursor: Option<&OrganizationRosterCursor>,
        limit: OrganizationRosterPageLimit,
    ) -> Result<OrganizationRosterPage, OrganizationRosterError> {
        let after = cursor
            .map(OrganizationRosterCursor::parse_v1_organization_id)
            .transpose()
            .map_err(|_| OrganizationRosterError::InvalidCursor)?;
        let limit = u8::from(limit);
        let bound = sql_u32(u32::from(limit) + 1)?;
        let query = match &after {
            None => Statement {
                sql: "SELECT id FROM organization_roster ORDER BY id ASC LIMIT ?",
                args: vec![bound],
            },
            Some(id) => Statement {
                sql: "SELECT id FROM organization_roster WHERE id > ? ORDER BY id ASC LIMIT ?",
                args: vec![SqlValue::Text(id.as_str().to_owned()), bound],
            },
        };
        let rows = self.store.read(query).await?.rows;
        let mut ids = Vec::with_capacity(rows.len());
        let corrupt = || StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: "organization_roster.id".into(),
            },
        };
        // Decode even the lookahead before minting an advancing cursor.
        for row in rows {
            let raw = decode_text_col(row.first(), "organization_roster.id")?;
            let id = OrganizationId::try_from(raw).map_err(|_| corrupt())?;
            if ids
                .last()
                .or(after.as_ref())
                .is_some_and(|prev| prev >= &id)
            {
                return Err(corrupt().into());
            }
            ids.push(id);
        }
        let next_cursor = if ids.len() > usize::from(limit) {
            ids.truncate(usize::from(limit));
            Some(OrganizationRosterCursor::for_organization(
                ids.last().ok_or_else(corrupt)?,
            ))
        } else {
            None
        };
        Ok(OrganizationRosterPage {
            organization_ids: ids,
            next_cursor,
        })
    }

    pub async fn answer(
        &self,
        request: OrganizationRosterRequest,
    ) -> Result<OrganizationRosterReply, OrganizationRosterError> {
        match request {
            OrganizationRosterRequest::OrganizationExists { organization_id } => {
                Ok(OrganizationRosterReply::OrganizationExists {
                    exists: self.organization_exists(&organization_id).await?,
                    organization_id,
                })
            }
            OrganizationRosterRequest::ListOrganizationIdsPage { cursor, limit } => {
                let page = self
                    .list_organization_ids_page(cursor.as_ref(), limit)
                    .await?;
                Ok(OrganizationRosterReply::OrganizationIdsPage {
                    organization_ids: page.organization_ids,
                    next_cursor: page.next_cursor,
                })
            }
        }
    }
}

#[cfg(test)]
#[path = "organization_roster_test.rs"]
mod tests;
