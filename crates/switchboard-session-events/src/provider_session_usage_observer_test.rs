use std::sync::{Arc, Mutex as StdMutex};

use message_board::SessionRef;
use session_event_model::{SessionEvent, SessionItem, SessionItemKind};

use super::{ProviderSessionEventHub, SessionUsageObserver};

#[derive(Default)]
struct RecordedUsage(StdMutex<Vec<(String, String)>>);

impl SessionUsageObserver for RecordedUsage {
    fn usage_observed(&self, session: &SessionRef, usage_json: &str) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((
                session.session_id.as_str().to_owned(),
                usage_json.to_owned(),
            ));
    }
}

fn item(item_id: &str, kind: SessionItemKind, text: Option<&str>) -> SessionEvent {
    SessionEvent::ItemStarted {
        item: SessionItem {
            item_id: item_id.to_owned(),
            kind,
            text: text.map(str::to_owned),
        },
    }
}

#[tokio::test]
async fn the_observer_hears_each_published_usage_report_and_nothing_else() {
    // Arrange

    let hub = ProviderSessionEventHub::new(
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
    );
    let session: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": "019abcde-f001-7a23-8b45-6789abcdef24", "endpointId": "claude-local"},
        "sessionId": "usage-session"
    }))
    .expect("session");
    // A report published before any observer is installed is not replayed later.
    hub.publish(
        session.clone(),
        item("usage-0", SessionItemKind::Usage, Some(r#"{"used":0}"#)),
    )
    .await
    .expect("publish");
    let usage = Arc::new(RecordedUsage::default());
    assert!(hub.install_usage_observer(usage.clone()));
    assert!(
        !hub.install_usage_observer(Arc::new(RecordedUsage::default())),
        "a hub has one usage observer"
    );

    // Act: two usage reports around a non-usage item and an empty usage item.
    let first = r#"{"used":1,"_meta":{"_claude/rateLimit":{"status":"rejected"}}}"#;
    let second = r#"{"used":2}"#;
    for event in [
        item("usage-1", SessionItemKind::Usage, Some(first)),
        item(
            "info-1",
            SessionItemKind::SessionInfo,
            Some(r#"{"title":"t"}"#),
        ),
        item("usage-empty", SessionItemKind::Usage, None),
        item("usage-2", SessionItemKind::Usage, Some(second)),
    ] {
        hub.publish(session.clone(), event).await.expect("publish");
    }

    // Assert
    let heard = usage
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(
        heard,
        vec![
            ("usage-session".to_owned(), first.to_owned()),
            ("usage-session".to_owned(), second.to_owned()),
        ]
    );
}

#[test]
fn raw_command_lists_preserve_duplicates_order_and_empty_updates() {
    #[derive(Default)]
    struct Lists(StdMutex<Vec<(String, Vec<String>)>>);
    impl super::SessionCommandListObserver for Lists {
        fn commands_observed(&self, session: &SessionRef, names: &[String]) {
            self.0
                .lock()
                .unwrap()
                .push((session.session_id.as_str().to_owned(), names.to_vec()));
        }
    }
    let hub = ProviderSessionEventHub::new(
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
    );
    let session:SessionRef=serde_json::from_value(serde_json::json!({"endpoint":{"serviceId":"019abcde-f001-7a23-8b45-6789abcdef24","endpointId":"claude-local"},"sessionId":"command-session"})).unwrap();
    let seen = Arc::new(Lists::default());
    assert!(hub.install_command_list_observer(seen.clone()));
    assert!(!hub.install_command_list_observer(Arc::new(Lists::default())));
    let names = vec![
        "switchboard:x".to_owned(),
        "Other".to_owned(),
        "switchboard:x".to_owned(),
    ];
    hub.publish_command_list(&session, &names);
    hub.publish_command_list(&session, &[]);
    assert_eq!(
        *seen.0.lock().unwrap(),
        [
            ("command-session".into(), names),
            ("command-session".into(), vec![])
        ]
    );
}
