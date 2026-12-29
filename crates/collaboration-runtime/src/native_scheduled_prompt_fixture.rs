use super::*;
use crate::NativeControlBackend;
use std::sync::atomic::{AtomicUsize, Ordering};
pub(super) fn backend(
    codex_home: std::path::PathBuf,
    socket: std::path::PathBuf,
    schemas: Arc<NativePayloadSchemas>,
) -> NativeControlBackend {
    let service = "01960000-0000-7000-8000-000000000003";
    let endpoint = json!({"serviceId":service,"endpointId":"codex-local"});
    let generation = json!({"serviceEpoch":service,"generation":1});
    let backend = NativeControlBackend {
        account: None,
        endpoint: serde_json::from_value(endpoint).unwrap(),
        gate: Default::default(),
        codex_home,
    };
    backend
        .gate
        .activate(
            serde_json::from_value(generation).unwrap(),
            socket,
            Some(schemas),
        )
        .unwrap();
    backend
}

pub(super) const BUSY: Outcome = Outcome::StartFailed {
    reason: StartFailureReason::SessionBusy,
};

#[derive(Default)]
pub(super) struct Reports {
    pub(super) accepted: tokio::sync::Notify,
    marks: AtomicUsize,
    outcomes: Mutex<Vec<Outcome>>,
}

impl ScheduledPromptOutcomes for Reports {
    fn mark_submission_started(&self) {
        self.marks.fetch_add(1, Ordering::SeqCst);
    }
    fn report(&self, outcome: Outcome) -> BoxFuture<'_, ()> {
        if matches!(outcome, Outcome::TurnAccepted { .. }) {
            self.accepted.notify_one();
        }
        self.outcomes.lock().unwrap().push(outcome);
        Box::pin(std::future::ready(()))
    }
}

impl Reports {
    pub(super) fn check(&self, marks: usize, expected: &[Outcome]) {
        assert_eq!(self.marks.load(Ordering::SeqCst), marks);
        assert_eq!(*self.outcomes.lock().unwrap(), expected);
    }
}

pub(super) fn failed(message: &str) -> Outcome {
    Outcome::TurnFailed {
        summary: message.to_owned().try_into().unwrap(),
    }
}
