use std::path::{Path, PathBuf};
use std::sync::Arc;

use fleet_identity_protocol::OrganizationId;
use sqlx::Connection;
use tempfile::TempDir;
use tokio::sync::OnceCell;

use super::SessionStoreFixture;

pub(super) fn fresh_store_path(organization: &OrganizationId) -> (TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let path = root
        .path()
        .join(format!("{}.sqlite", organization.as_str()));
    (root, path)
}

pub(super) async fn copy_migrated_store(destination: &Path) {
    // Each nextest process runs one current-thread test. Drop its template
    // when the test thread exits, after all generated cases have used it.
    thread_local! {
        static TEMPLATE: Arc<OnceCell<(TempDir, PathBuf)>> = Arc::default();
    }

    let template = TEMPLATE.with(Arc::clone);
    let (_, template_path) = template
        .get_or_init(|| async {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("central.sqlite");
            let mut connection = SessionStoreFixture::open_path(&path).await;
            fleet_storage_schema::workspace_migrations::central_migrator()
                .run(&mut connection)
                .await
                .unwrap();
            // Close the only writer before publishing the unseeded database for copying.
            connection.close().await.unwrap();
            (root, path)
        })
        .await;
    std::fs::copy(template_path, destination).unwrap();
}
