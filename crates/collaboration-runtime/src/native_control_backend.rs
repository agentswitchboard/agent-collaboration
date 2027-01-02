//! The Codex native control backend the session operations call: the endpoint it serves and
//! the generation gate that admits each call. No provider policy or native process ownership.
use collaboration_protocol::EndpointRef;

#[derive(Clone)]
pub struct NativeControlBackend {
    pub endpoint: EndpointRef,
    pub gate: crate::NativeGenerationGate,
    pub codex_home: std::path::PathBuf,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoadedThreads {
    data: Vec<String>,
    next_cursor: Option<String>,
}

impl crate::NativeAdmission {
    pub async fn has_loaded_thread(&self, session_id: &str) -> Result<bool, &'static str> {
        use codex_native_integration::{NativeOperation, NativeProtocolConnection};
        let Some(schemas) = self.schemas() else {
            return Err("app_server_schemas_unavailable");
        };
        let Ok(mut native) = NativeProtocolConnection::connect(self.backend_path()).await else {
            return Err("app_server_connect_failed");
        };
        let Ok(page) = native
            .request_validated(
                &schemas,
                NativeOperation::ListLoadedThreads,
                serde_json::json!({}),
            )
            .await
        else {
            return Err("app_server_list_failed");
        };
        let Ok(page) = serde_json::from_value::<LoadedThreads>(page) else {
            return Err("app_server_invalid_response");
        };
        if page.next_cursor.is_some()
            || page
                .data
                .iter()
                .any(|id| uuid::Uuid::parse_str(id).is_err())
        {
            return Err("app_server_invalid_response");
        }
        Ok(page.data.iter().any(|id| id == session_id))
    }
}
