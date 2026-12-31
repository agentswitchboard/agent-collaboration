use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn only_safe_warn_and_error_fields_reach_the_sink() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let saved = events.clone();
    let sink = WorkerDiagnostics(move |level: Level, line: &str| {
        saved.lock().unwrap().push((level, line.to_owned()))
    });
    tracing::subscriber::with_default(sink, || {
        tracing::debug!("private");
        tracing::trace!("private");
        tracing::info!("private");
        tracing::warn!(target:"collaboration_central_core::mail_delivery_authority", token="private", count=3_u64, message = "skipping corrupt mail offer");
        tracing::warn!(
            target: "fleet_schedules::schedules::s4b_schedule_reconnect",
            machine_id = "private", schedule_id = %"private", field = ?"private",
            message = "skipping corrupt reconnect schedule"
        );
        tracing::warn!(
            target: "collaboration_central_cloudflare::workspace_machine_link",
            machine_id = "private", error = %"private",
            message = "schedule catch-up failed during Welcome"
        );
        tracing::warn!(target: "fleet_schedules", message = "private");
        tracing::error!(target:"private",secret=?String::from("private"),"private {}", 42);
    });
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            (
                Level::WARN,
                "collaboration_central_core skipping corrupt mail offer count=3".to_owned()
            ),
            (
                Level::WARN,
                "fleet_schedules skipping corrupt reconnect schedule".to_owned()
            ),
            (
                Level::WARN,
                "worker schedule catch-up failed during Welcome".to_owned()
            ),
            (
                Level::WARN,
                "fleet_schedules diagnostic redacted".to_owned()
            ),
            (Level::ERROR, "worker diagnostic redacted".to_owned())
        ]
    );
}

#[test]
fn repeated_entry_keeps_the_installed_subscriber() {
    install();
    install();
    assert!(INSTALL.is_completed());
}
