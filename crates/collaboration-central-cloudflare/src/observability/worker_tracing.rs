//! Worker diagnostics carry only static classifications. Never format arbitrary event values.
use std::sync::Once;
use tracing::{
    Event, Level, Metadata, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};

static INSTALL: Once = Once::new();

pub(super) fn install() {
    INSTALL.call_once(|| {
        if tracing::subscriber::set_global_default(WorkerDiagnostics(console)).is_err() {
            worker::console_warn!("Central tracing subscriber already registered");
        }
    });
}

fn console(level: Level, line: &str) {
    if level == Level::ERROR {
        worker::console_error!("{}", line);
    } else {
        worker::console_warn!("{}", line);
    }
}

#[derive(Default)]
struct SafeFields {
    message: Option<&'static str>,
    count: Option<u64>,
}

impl Visit for SafeFields {
    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = [
                "releasing corrupt direct claim",
                "skipping corrupt mail offer",
                "skipping corrupt mail admission",
                "remote mail source unavailable",
                "skipping corrupt approval display lookup",
                "skipping corrupt approval display row",
                "skipping corrupt approval notice row during recovery",
                "skipping corrupt reconnect schedule",
                "schedule catch-up failed during Welcome",
            ]
            .into_iter()
            .find(|label| *label == value);
        }
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        if field.name() == "count" {
            self.count = Some(value);
        }
    }
}

struct WorkerDiagnostics<Sink>(Sink);
impl<Sink: Fn(Level, &str) + Send + Sync + 'static> Subscriber for WorkerDiagnostics<Sink> {
    fn enabled(&self, meta: &Metadata<'_>) -> bool {
        meta.is_event() && *meta.level() <= Level::WARN
    }
    fn event(&self, event: &Event<'_>) {
        let meta = event.metadata();
        if !self.enabled(meta) {
            return;
        }
        let mut fields = SafeFields::default();
        event.record(&mut fields);
        let target = match meta.target().split("::").next() {
            Some("collaboration_central_core") => "collaboration_central_core",
            Some("fleet_approvals") => "fleet_approvals",
            Some("fleet_schedules") => "fleet_schedules",
            _ => "worker",
        };
        let message = fields.message.unwrap_or("diagnostic redacted");
        let count = fields
            .count
            .map(|v| format!(" count={v}"))
            .unwrap_or_default();
        (self.0)(*meta.level(), &format!("{target} {message}{count}"));
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_non_zero_u64(std::num::NonZeroU64::MIN)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

#[cfg(test)]
#[path = "worker_tracing_test.rs"]
mod tests;
