//! Local default selection refusals through the enrolled V16 Host fixture.

use super::{HostConversationFixture, fixture_session_key_custody, router_default, start_request};
use crate::provider_session_registration::RegistrationFailure;
use router_clock::ManualClock;
use serde_json::json;
use std::{path::Path, sync::Arc};

pub(super) async fn assert_unavailable_defaults(
    system: &switchboard_message_system::MessageSystem,
    clock: &Arc<ManualClock>,
    custody_root: &Path,
) {
    for settings in [
        json!({}),
        json!({"sessions":{"defaultWorkspaceId":"not-a-workspace-id"}}),
    ] {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            crate::router_settings_path(root.path()),
            settings.to_string(),
        )
        .unwrap();
        let host = HostConversationFixture::start(
            root.path(),
            system,
            clock.clone(),
            fixture_session_key_custody(custody_root),
        )
        .await;
        let authority = router_default();
        let request = start_request(&host, root.path(), &authority);
        let operation = request.operation_id.clone();
        let answer = host
            .supervisor
            .inner
            .central_start_admission
            .get()
            .unwrap()
            .admit_exact_start(request, authority);
        match (settings.get("sessions"), answer) {
            (None, Err(RegistrationFailure::RouterDefaultWorkspaceMissing))
            | (Some(_), Err(RegistrationFailure::RouterDefaultWorkspaceInvalid)) => {}
            _ => panic!("expected the specific typed Router-default refusal for {settings}"),
        }
        let mut store = host.store.lock().await;
        assert!(store.inspect(&operation).await.unwrap().is_none());
        assert!(
            store
                .list_sessions(&host.binding.endpoint)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            !root.path().join("provider.json").exists(),
            "no provider session/new"
        );
        drop(store);
        host.supervisor.shutdown().await.unwrap();
    }
}
