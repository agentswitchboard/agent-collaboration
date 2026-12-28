use super::*;
use tokio::sync::mpsc;
use tracing_subscriber::layer::SubscriberExt;

struct StopWarnings(mpsc::UnboundedSender<String>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for StopWarnings {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if *event.metadata().level() == tracing::Level::WARN {
            event.record(
                &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                    if field.name() == "message" {
                        self.0.send(format!("{value:?}")).unwrap();
                    }
                },
            );
        }
    }
}

#[tokio::test]
async fn signal_listener_ends_with_the_host_even_if_no_second_signal_arrives() {
    let (send, mut recv) = mpsc::unbounded_channel();
    let signals = HostStopSignals::spawn(stream::poll_fn(move |cx| recv.poll_recv(cx)));
    send.send(SignalKind::hangup()).unwrap();
    signals.stop_requested.cancelled().await;
    assert!(!signals.stop_now.is_cancelled());
    signals.close().await;
    assert!(send.is_closed());
}

#[tokio::test]
async fn only_an_explicit_second_signal_ends_the_save_wait() {
    let (sender, mut warnings) = mpsc::unbounded_channel();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(StopWarnings(sender)));
    for first in [
        SignalKind::interrupt(),
        SignalKind::terminate(),
        SignalKind::hangup(),
    ] {
        for second in [SignalKind::interrupt(), SignalKind::terminate()] {
            let (send, mut recv) = mpsc::unbounded_channel();
            let incoming = stream::poll_fn(|cx| recv.poll_recv(cx));
            let requested = CancellationToken::new();
            let now = CancellationToken::new();
            let listener = watch_stop_signals(incoming, requested.clone(), now.clone());
            tokio::pin!(listener);
            assert!(futures_util::poll!(&mut listener).is_pending());
            assert!(!requested.is_cancelled());
            send.send(first).unwrap();
            assert!(futures_util::poll!(&mut listener).is_pending());
            assert!(requested.is_cancelled());
            assert!(!now.is_cancelled());
            send.send(SignalKind::hangup()).unwrap();
            assert!(futures_util::poll!(&mut listener).is_pending());
            assert!(!now.is_cancelled());
            assert!(warnings.try_recv().is_err());
            send.send(second).unwrap();
            send.send(second).unwrap();
            assert!(futures_util::poll!(&mut listener).is_ready());
            assert!(now.is_cancelled());
            assert_eq!(
                warnings.try_recv().unwrap(),
                "second stop request: unsaved records are given up"
            );
            assert!(warnings.try_recv().is_err());
        }
    }
}
