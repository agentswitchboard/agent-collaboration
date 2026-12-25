use super::*;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::{
    Layer,
    layer::{Context, SubscriberExt},
};

type Fields = BTreeMap<&'static str, String>;

#[derive(Clone, Default)]
struct LaunchEvents(Arc<Mutex<Vec<(Level, Fields)>>>);

impl<S: Subscriber> Layer<S> for LaunchEvents {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        assert_eq!(
            event.metadata().target(),
            "codex_router_host::provider_startup_composition"
        );
        let mut fields = Fields::new();
        event.record(
            &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                fields.insert(field.name(), format!("{value:?}"));
            },
        );
        self.0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), fields));
    }
}

fn capture_launch(
    qualification: &Result<ClaudeLaunchIdentity, ClaudeLaunchUnavailable>,
) -> Vec<(Level, Fields)> {
    let events = LaunchEvents::default();
    let subscriber = tracing_subscriber::registry().with(events.clone());
    tracing::subscriber::with_default(subscriber, || {
        log_claude_launch_qualification(qualification)
    });
    std::mem::take(&mut *events.0.lock().unwrap())
}

#[test]
fn unqualified_claude_launch_warns_once_with_only_reason_and_qualified_version() {
    for reason in [
        ClaudeLaunchUnavailable::UnsupportedArguments,
        ClaudeLaunchUnavailable::ExecutableUnavailable,
        ClaudeLaunchUnavailable::UnrecognizedShim,
        ClaudeLaunchUnavailable::UnqualifiedPackage,
        ClaudeLaunchUnavailable::NodeUnavailable,
        ClaudeLaunchUnavailable::PublicApiUnavailable,
    ] {
        let events = capture_launch(&Err(reason));

        let expected = Fields::from([
            (
                "message",
                "Claude runs on an unqualified adapter".to_owned(),
            ),
            ("reason", format!("{reason:?}")),
            (
                "qualified_version",
                format!("{QUALIFIED_CLAUDE_ACP_VERSION:?}"),
            ),
        ]);
        assert_eq!(events, [(Level::WARN, expected)]);
    }
}

#[test]
fn qualified_claude_launch_keeps_the_original_info_event_only() {
    let identity = ClaudeLaunchIdentity {
        node: "fixture/node".into(),
        node_version: "26.11.1".to_owned(),
        library: "fixture/lib.js".into(),
        sdk: "fixture/sdk.mjs".into(),
        serve: "fixture/serve.js".into(),
        protocol: "fixture/protocol.js".into(),
    };

    let events = capture_launch(&Ok(identity));

    let expected = Fields::from([
        ("message", "qualified Claude ACP metadata launch".to_owned()),
        ("node", "fixture/node".to_owned()),
        ("node_version", "26.11.1".to_owned()),
        ("library", "fixture/lib.js".to_owned()),
        ("sdk", "fixture/sdk.mjs".to_owned()),
    ]);
    assert_eq!(events, [(Level::INFO, expected)]);
}
