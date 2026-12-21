//! Real v1 opens on the singleton's storage, before the normal v2 open.
use super::{DoStatementStore, KekLedgerObject};
use crate::statement_store;
use collaboration_central_core::kek_ledger::{KekLedgerPort, KekLedgerStore, KekLedgerTestSupport};
use fleet_storage_schema::workspace_migrations::before_organization_roster_migrator;
use sqlx_core::migrate::MigrateError;
use sqlx_durable_object::{
    DoConnection,
    migrate::{MigrationRunError, run_migrations},
};
use std::sync::Arc;
use worker::{Response, Result};

enum OpenFailure {
    MissingRosterMigration,
    Other,
}

impl From<sqlx_core::Error> for OpenFailure {
    fn from(_: sqlx_core::Error) -> Self {
        Self::Other
    }
}

impl KekLedgerObject {
    pub(super) async fn seed_ledger_v1(&self) -> Result<Response> {
        let connection = DoConnection::new(self.state.storage());
        statement_store::migrate(&connection, Arc::new(before_organization_roster_migrator()))
            .await
            .map_err(|e| worker::Error::RustError(e.to_string()))?;
        let store = DoStatementStore::new(&connection);
        let ledger = KekLedgerStore::new(&store, &self.clock, &self.ids);
        ledger
            .raise_write_floor(2)
            .await
            .map_err(|e| worker::Error::RustError(e.to_string()))?;
        ledger
            .seed_reservation_count(2, 7)
            .await
            .map_err(|e| worker::Error::RustError(e.to_string()))?;
        Self::ledger_history(&store).await
    }

    // Match the policy error before the normal host adapter erases its type.
    pub(super) async fn open_ledger_v1(&self) -> Result<Response> {
        let connection = DoConnection::new(self.state.storage());
        let result = connection
            .transaction(|tx| async move {
                run_migrations(&tx, &before_organization_roster_migrator())
                    .await
                    .map_err(|error| match error {
                        MigrationRunError::Policy(MigrateError::VersionMissing(2)) => {
                            OpenFailure::MissingRosterMigration
                        }
                        _ => OpenFailure::Other,
                    })
            })
            .await;
        match result {
            Err(OpenFailure::MissingRosterMigration) => Response::from_json(&"VersionMissing(2)"),
            _ => Response::error("unexpected v1 ledger open result", 500),
        }
    }

    pub(super) async fn ledger_history(store: &DoStatementStore<'_>) -> Result<Response> {
        use collaboration_central_core::kek_ledger::StatementStore as _;
        let history = store
            .read(collaboration_central_core::storage_conformance::list_applied_migrations())
            .await;
        Response::from_json(&history)
    }
}
