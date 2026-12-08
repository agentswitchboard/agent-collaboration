use std::sync::{Arc, Mutex as StdMutex};

use message_board::SessionRef;
use session_event_model::{SessionEvent, SessionItem, SessionItemKind};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

use super::{ProviderSessionEventHub, SessionTitleObserver};

#[derive(Default)]
struct RecordedTitles(StdMutex<Vec<(String, Option<String>)>>);

impl SessionTitleObserver for RecordedTitles {
    fn title_changed(&self, session: &SessionRef, title: Option<&str>) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((
                session.session_id.as_str().to_owned(),
                title.map(str::to_owned),
            ));
    }
}

fn session_info(item_id: &str, update: &serde_json::Value) -> SessionEvent {
    SessionEvent::ItemStarted {
        item: SessionItem {
            item_id: item_id.to_owned(),
            kind: SessionItemKind::SessionInfo,
            text: Some(update.to_string()),
        },
    }
}

#[tokio::test]
async fn the_observer_hears_each_committed_title_change_once() {
    // Arrange
    let root = tempfile::tempdir().expect("root");
    let store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("store");
    let hub = ProviderSessionEventHub::new(
        Arc::new(Mutex::new(store)),
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
    );
    let titles = Arc::new(RecordedTitles::default());
    assert!(hub.install_title_observer(titles.clone()));
    assert!(
        !hub.install_title_observer(Arc::new(RecordedTitles::default())),
        "a hub has one title observer"
    );
    let session: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": "019abcde-f001-7a23-8b45-6789abcdef24", "endpointId": "claude-local"},
        "sessionId": "titled-session"
    }))
    .expect("session");

    // Act: a title, the same title again, an update naming no title, a new
    // title, then a cleared title.
    for (item, update) in [
        ("info-1", serde_json::json!({"title": "First title"})),
        ("info-2", serde_json::json!({"title": "First title"})),
        (
            "info-3",
            serde_json::json!({"updatedAt": "2026-12-08T00:00:00Z"}),
        ),
        ("info-4", serde_json::json!({"title": "Second title"})),
        ("info-5", serde_json::json!({"title": null})),
    ] {
        hub.publish(session.clone(), session_info(item, &update))
            .await
            .expect("publish");
    }

    // Assert
    let heard = titles
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(
        heard,
        vec![
            ("titled-session".to_owned(), Some("First title".to_owned())),
            ("titled-session".to_owned(), Some("Second title".to_owned())),
            ("titled-session".to_owned(), None),
        ]
    );
}
