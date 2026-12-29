use std::{path::Path, sync::Arc};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

pub(super) async fn open_provider_store(
    directory: &Path,
) -> Option<Arc<Mutex<ProviderOperationStore>>> {
    match ProviderOperationStore::open(&directory.join("provider-operations.sqlite")).await {
        Ok(store) => Some(Arc::new(Mutex::new(store))),
        Err(_) => {
            tracing::warn!(
                "provider operation storage unavailable; external providers remain disabled"
            );
            None
        }
    }
}
