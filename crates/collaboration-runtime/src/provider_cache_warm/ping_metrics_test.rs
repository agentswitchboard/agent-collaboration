use super::*;
use opentelemetry::metrics::MeterProvider;
use opentelemetry_sdk::metrics::{
    InMemoryMetricExporter, SdkMeterProvider,
    data::{AggregatedMetrics, MetricData},
};

#[test]
fn exported_ping_points_have_only_bounded_labels() {
    let exporter = InMemoryMetricExporter::default();
    let provider = SdkMeterProvider::builder()
        .with_periodic_exporter(exporter.clone())
        .build();
    let metrics = PingMetrics::new(provider.meter("codex-router-host"));
    let record = WarmPingRecord {
        quiet_duration: std::time::Duration::from_secs(3300),
        ping_index: 1,
        cached_tokens: Some(900),
        new_tokens: Some(100),
        outcome: WarmPingOutcome::Hit,
    };
    metrics.observe(
        &record,
        55.0,
        [
            KeyValue::new("harness", "claude"),
            KeyValue::new("router_version", "test"),
            KeyValue::new("outcome", "hit"),
        ],
    );
    provider.force_flush().unwrap();
    let exported = exporter.get_finished_metrics().unwrap();
    let mut points = Vec::new();
    for metric in exported
        .iter()
        .flat_map(|batch| batch.scope_metrics())
        .flat_map(|scope| scope.metrics())
    {
        match metric.data() {
            AggregatedMetrics::U64(MetricData::Sum(sum)) => {
                for point in sum.data_points() {
                    let mut keys = point
                        .attributes()
                        .map(|a| a.key.as_str())
                        .collect::<Vec<_>>();
                    keys.sort();
                    match metric.name() {
                        "codex_router_keep_warm_pings_total" => assert_eq!(
                            keys,
                            ["harness", "idle_bucket", "outcome", "router_version"]
                        ),
                        "codex_router_keep_warm_tokens_total" => {
                            assert_eq!(keys, ["harness", "outcome", "router_version", "token_kind"])
                        }
                        other => panic!("unexpected counter {other}"),
                    }
                    points.push(point.value());
                }
            }
            AggregatedMetrics::F64(MetricData::Histogram(hist)) => {
                assert_eq!(metric.name(), "codex_router_keep_warm_quiet_minutes");
                let point = hist.data_points().next().unwrap();
                let mut keys = point
                    .attributes()
                    .map(|a| a.key.as_str())
                    .collect::<Vec<_>>();
                keys.sort();
                assert_eq!(keys, ["harness", "outcome", "router_version"]);
                assert_eq!(point.sum(), 55.0);
                points.push(point.count());
            }
            AggregatedMetrics::F64(_) | AggregatedMetrics::U64(_) | AggregatedMetrics::I64(_) => {
                panic!("unexpected instrument")
            }
        }
    }
    points.sort();
    assert_eq!(points, [1, 1, 100, 900]);
}
