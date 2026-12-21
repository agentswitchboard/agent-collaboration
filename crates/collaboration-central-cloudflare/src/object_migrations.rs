//! The SQLx migrations each object kind runs when it opens.
//!
//! WorkspaceStore uses the approved business schema, FleetRegistryObject uses its own
//! independent restore-domain migration history, and the widget apparatus
//! selects its own explicit test-only fixture.

use sqlx_core::migrate::Migrator;
use std::sync::{Arc, LazyLock};

static WORKSPACE_STORE: LazyLock<Arc<Migrator>> =
    LazyLock::new(|| Arc::new(fleet_storage_schema::workspace_migrations::workspace_migrator()));
static FLEET_REGISTRY_STORE: LazyLock<Arc<Migrator>> = LazyLock::new(|| {
    Arc::new(fleet_storage_schema::workspace_migrations::fleet_registry_migrator())
});
/// The explicit widget apparatus selects this fixture, never the business runtime.
#[cfg(feature = "test-support")]
static WIDGET_STORE: LazyLock<Arc<Migrator>> =
    LazyLock::new(|| Arc::new(collaboration_central_core::storage_conformance::widgets_migrator()));

/// Every workspace store.
pub(crate) fn workspace_store() -> Arc<Migrator> {
    Arc::clone(&WORKSPACE_STORE)
}

/// The global fleet registry Durable Object (`FLEET_REGISTRY`, name `"global"`).
pub(crate) fn fleet_registry_store() -> Arc<Migrator> {
    Arc::clone(&FLEET_REGISTRY_STORE)
}

#[cfg(feature = "test-support")]
pub(crate) fn widgets_store() -> Arc<Migrator> {
    Arc::clone(&WIDGET_STORE)
}
