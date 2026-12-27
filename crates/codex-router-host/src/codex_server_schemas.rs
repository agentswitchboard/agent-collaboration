//! The message schemas of the installed Codex, which every managed server is spoken to with.
use crate::{native_schema_cache::NativeSchemaCache, native_schema_exports::export_native_schema};
use codex_native_integration::{ExecutableIdentity, NativePayloadSchemas, NativeSchemaExport};
use std::{path::PathBuf, sync::Arc};

/// Codex can be replaced while the Host runs. The export of the last executable is kept; the
/// first one is the shared server's, so most Hosts never make one here.
pub(crate) struct CodexServerSchemas {
    /// Apart from the shared server's exports, which that start clears away.
    folder: PathBuf,
    last: tokio::sync::Mutex<Last>,
}

struct Last {
    export: Option<Arc<NativeSchemaExport>>,
    compiled: NativeSchemaCache,
}

impl CodexServerSchemas {
    pub(crate) fn new(folder: PathBuf, shared: Option<Arc<NativeSchemaExport>>) -> Self {
        Self {
            folder,
            last: tokio::sync::Mutex::new(Last {
                export: shared,
                compiled: NativeSchemaCache::default(),
            }),
        }
    }

    /// One export at a time, because an export first clears away abandoned ones.
    pub(crate) async fn of(
        &self,
        executable: &ExecutableIdentity,
    ) -> Result<Arc<NativePayloadSchemas>, String> {
        let mut last = self.last.lock().await;
        let known = last
            .export
            .clone()
            .filter(|export| export.executable() == executable);
        let export = match known {
            Some(export) => export,
            None => {
                let export = export_native_schema(executable, &self.folder)
                    .await
                    .map_err(|error| format!("its message schemas could not be read: {error}"))?;
                last.export.insert(Arc::new(export)).clone()
            }
        };
        last.compiled
            .resolve(export.bundle())
            .filter(|schemas| schemas.supports_server_messages())
            .ok_or_else(|| "this version of Codex speaks an unknown protocol".to_owned())
    }
}
