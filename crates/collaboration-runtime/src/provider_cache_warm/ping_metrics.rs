//! One observation per completed warm prompt. Session identity stays in the log.
use super::WarmHarness;
use opentelemetry::{
    KeyValue,
    metrics::{Counter, Histogram, Meter},
};
use provider_session_machines::session_warm_machine::{WarmPingOutcome, WarmPingRecord};
use std::sync::OnceLock;

struct PingMetrics {
    pings: Counter<u64>,
    tokens: Counter<u64>,
    quiet: Histogram<f64>,
}

impl PingMetrics {
    fn new(meter: Meter) -> Self {
        Self {
            pings: meter
                .u64_counter("codex_router_keep_warm_pings_total")
                .build(),
            tokens: meter
                .u64_counter("codex_router_keep_warm_tokens_total")
                .build(),
            quiet: meter
                .f64_histogram("codex_router_keep_warm_quiet_minutes")
                .with_unit("min")
                .build(),
        }
    }
    fn observe(&self, record: &WarmPingRecord, minutes: f64, common: [KeyValue; 3]) {
        let bucket = match record.quiet_duration.as_secs() / 60 {
            0..=4 => "under_5",
            5..=14 => "5_14",
            15..=29 => "15_29",
            30..=59 => "30_59",
            _ => "60_plus",
        };
        self.quiet.record(minutes, &common);
        let [h, v, o] = common;
        self.pings.add(
            1,
            &[
                h.clone(),
                v.clone(),
                o.clone(),
                KeyValue::new("idle_bucket", bucket),
            ],
        );
        for (kind, count) in [("cached", record.cached_tokens), ("new", record.new_tokens)] {
            if let Some(count) = count {
                self.tokens.add(
                    count,
                    &[
                        h.clone(),
                        v.clone(),
                        o.clone(),
                        KeyValue::new("token_kind", kind),
                    ],
                );
            }
        }
    }
}

pub(super) fn record_ping(harness: WarmHarness, session_id: &str, record: WarmPingRecord) {
    static METRICS: OnceLock<PingMetrics> = OnceLock::new();
    let harness = match harness {
        WarmHarness::Claude => "claude",
        WarmHarness::Codex => "codex",
        WarmHarness::Cursor => "cursor",
        WarmHarness::Antigravity => "antigravity",
    };
    let outcome = match record.outcome {
        WarmPingOutcome::Hit => "hit",
        WarmPingOutcome::Miss => "miss",
        WarmPingOutcome::Unknown => "unknown",
    };
    let router_version = env!("CARGO_PKG_VERSION");
    let quiet_minutes = record.quiet_duration.as_secs_f64() / 60.0;
    tracing::info!(target:"keep_warm_ping",event="keep_warm_ping_completed",harness,router_version,quiet_minutes,cached_tokens=record.cached_tokens,new_tokens=record.new_tokens,outcome,ping_index=record.ping_index,session_id);
    METRICS
        .get_or_init(|| PingMetrics::new(opentelemetry::global::meter("codex-router-host")))
        .observe(
            &record,
            quiet_minutes,
            [
                KeyValue::new("harness", harness),
                KeyValue::new("router_version", router_version),
                KeyValue::new("outcome", outcome),
            ],
        );
}

#[cfg(test)]
#[path = "ping_metrics_test.rs"]
mod tests;
