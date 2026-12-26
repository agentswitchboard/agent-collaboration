use super::*;
use crate::external_provider_supervisor::ConnectionShutdown;
use std::sync::Mutex;

fn admission(supports_load: bool, supports_mcp_http: bool) -> ExternalProviderAdmission {
    ExternalProviderAdmission {
        runtime_name: None,
        runtime_version: None,
        supports_load,
        supports_mcp_http,
        supports_steering: false,
    }
}

/// What the endpoint published is a promise to its callers. A worker that lost any of it
/// is refused by name, and one that kept or gained something is not.
#[test]
fn a_worker_must_do_everything_its_endpoint_published() {
    let published = published_capabilities(&admission(true, true), false).unwrap();
    let missing =
        |load, http, bridge| missing_capability(&published, &admission(load, http), bridge);
    assert_eq!(missing(true, true, false), None);
    // The Router's own bridge gives the same servers.
    assert_eq!(missing(true, false, true), None);
    let load = missing(false, true, false).unwrap();
    assert!(
        load.contains("Load") && !load.contains("CollaborationMcp"),
        "{load}"
    );
    let servers = missing(true, false, false).unwrap();
    assert!(
        servers.contains("CollaborationMcp") && !servers.contains("Load"),
        "{servers}"
    );
    let both = missing(false, false, false).unwrap();
    assert!(
        both.contains("Load") && both.contains("CollaborationMcp"),
        "{both}"
    );

    let little = published_capabilities(&admission(false, false), false).unwrap();
    assert_eq!(
        missing_capability(&little, &admission(true, true), false),
        None
    );
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut log = self
            .0
            .lock()
            .map_err(|_| std::io::Error::other("poisoned"))?;
        log.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_stop_that_did_not_end_cleanly_is_logged_by_name() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        ConnectionShutdown::Stopped.logged("clean-endpoint");
        ConnectionShutdown::OwnerFailedToJoin.logged("claude-local");
    });
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(
        log.contains("claude-local") && log.contains("reason="),
        "{log}"
    );
}
