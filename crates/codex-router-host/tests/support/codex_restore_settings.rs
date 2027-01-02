//! Exercise the saved choices through the real owner reducer and session log.
use super::{Host, ProviderOperationStore};

#[tokio::test]
async fn codex_retired_model_reports_the_fallback_and_skips_its_dependent_effort() {
    let host = Host::open().await;
    let mut store =
        ProviderOperationStore::open(&host._root.path().join("provider-operations.sqlite"))
            .await
            .unwrap();
    store
        .record_session_selection(&host.target, Some("retired"), Some("high"), 2)
        .await
        .unwrap();
    let record = store.session_record(&host.target).await.unwrap().unwrap();
    assert_eq!(record.resume.requested_model.as_deref(), Some("retired"));
    assert_eq!(record.resume.requested_effort.as_deref(), Some("high"));

    let _peer = host.restore(false, 1).await;
    let view = host
        .supervisor
        .client_capabilities(record, true, true, true)
        .await
        .unwrap();
    assert_eq!(view.current.model.as_deref(), Some("fixture"));
    assert_eq!(view.current.effort.as_deref(), Some("low"));
    let saved = host.saved(4).await;
    assert!(
        saved.iter().any(|item| item.contains("Saved model")
            && item.contains("retired")
            && item.contains("is no longer offered by the agent")
            && item.contains("fixture")),
        "{saved:?}"
    );
    assert!(
        saved.iter().any(|item| item.contains("Saved effort")
            && item.contains("high")
            && item.contains("could not be restored")
            && item.contains("low")),
        "{saved:?}"
    );
    host.supervisor.shutdown().await.unwrap();
}
