use std::sync::{Arc, Mutex, PoisonError};

use router_clock::ManualClock;
use switchboard_approval_ports::{
    LocalSessionBindingId, SessionBindingCustodyPort, approval_value_builders,
};

use super::SessionOwnerApprovalBindings;

#[derive(Default)]
struct EventLog {
    events: Mutex<Vec<String>>,
}

impl EventLog {
    fn push(&self, entry: String) {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(entry);
    }

    fn snapshot(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

struct RecordingCustody {
    log: Arc<EventLog>,
}

impl SessionBindingCustodyPort for RecordingCustody {
    type ManagedAssociation = String;

    fn register_session_binding(
        &self,
        binding: LocalSessionBindingId,
        association: Self::ManagedAssociation,
    ) {
        self.log
            .push(format!("custody.register:{association}:{binding:?}"));
    }

    fn retire_session_binding(&self, binding: LocalSessionBindingId) {
        self.log.push(format!("custody.retire:{binding:?}"));
    }
}

#[test]
fn binds_custody_before_harness_replaces_old_and_retires_both() {
    let (_, _, owner_values) = approval_value_builders();
    let clock = Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z".parse().expect("valid timestamp"),
    ));
    let log = Arc::new(EventLog::default());
    let custody = Arc::new(RecordingCustody {
        log: Arc::clone(&log),
    });
    let reg_log = Arc::clone(&log);
    let ret_log = Arc::clone(&log);
    let bindings = SessionOwnerApprovalBindings::new(
        custody,
        Arc::new(owner_values),
        clock,
        move |session_id, binding| {
            reg_log.push(format!("harness.register:{session_id}:{binding:?}"));
        },
        move |session_id, binding| {
            ret_log.push(format!("harness.retire:{session_id}:{binding:?}"));
        },
    );

    let assoc = "ep-a/sess-1".to_owned();
    bindings.bind_session(&assoc, "sess-1".to_owned());
    bindings.bind_session(&assoc, "sess-1".to_owned());
    bindings.retire_session(&assoc, "sess-1");

    let events = log.snapshot();
    assert_eq!(events.len(), 7);
    assert!(events[0].starts_with("custody.register:ep-a/sess-1:"));
    assert!(events[1].starts_with("harness.register:sess-1:"));
    assert!(events[2].starts_with("custody.register:ep-a/sess-1:"));
    assert!(events[3].starts_with("harness.register:sess-1:"));
    assert!(events[4].starts_with("custody.retire:"));
    assert!(events[5].starts_with("harness.retire:sess-1:"));
    assert!(events[6].starts_with("custody.retire:"));
}
