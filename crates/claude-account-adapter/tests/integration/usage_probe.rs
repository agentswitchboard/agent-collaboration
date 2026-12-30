use super::*;
use claude_account_adapter::{ClaudeAdapterError, ClaudeCliPort, ClaudeLaunchAuth};
use serde_json::{Value, json};
use switchboard_account_contracts::CreditsSummary;

fn program(root: &Path, reply: &str) -> PathBuf {
    let script = root.join("claude");
    let body = r#"#!/bin/sh
set -eu
[ "$*" = "-p --input-format stream-json --output-format stream-json --verbose" ]
cd "$CLAUDE_CONFIG_DIR"
IFS= read -r first
printf '%s\n' "$first" > requests
echo '{"type":"control_response","response":{"subtype":"success","request_id":"initialize","response":{}}}'
IFS= read -r second
printf '%s\n' "$second" >> requests
__REPLY__
"#;
    std::fs::write(&script, body.replace("__REPLY__", reply)).unwrap();
    private(&script);
    script
}

async fn probe(
    reply: Value,
) -> Result<switchboard_account_contracts::ProfileQuotaHealth, ClaudeAdapterError> {
    let fixture = Fixture::new();
    let response = json!({"type":"control_response","response":{"subtype":"success","request_id":"usage","response":reply}});
    let config = fixture.base.join("isolated");
    std::fs::create_dir(&config).unwrap();
    let script = program(&fixture.base, &format!("echo '{response}'"));
    let cli = NativeClaudeCli::new(script, manual_clock(), Duration::from_secs(5), vec![]);
    let result = cli.probe_quota(&config, &ClaudeLaunchAuth::OAuth).await;
    let requests: Vec<Value> = std::fs::read_to_string(config.join("requests"))
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(
        requests,
        [
            json!({"type":"control_request","request_id":"initialize","request":{"subtype":"initialize"}}),
            json!({"type":"control_request","request_id":"usage","request":{"subtype":"get_usage","skip_behaviors":true}}),
        ]
    );
    result
}

#[tokio::test]
async fn usage_controls_map_windows_model_limits_and_credits_without_a_prompt() {
    let health = probe(json!({"rate_limits_available":true,"rate_limits":{
        "five_hour":{"utilization":20.5,"resets_at":null},
        "seven_day":{"utilization":25,"resets_at":"2030-01-02T00:00:00Z"},
        "seven_day_opus":{"utilization":100,"resets_at":null},
        "seven_day_sonnet":{"utilization":10,"resets_at":null},
        "model_scoped":[{"display_name":"Fable","utilization":5,"resets_at":null}],
        "extra_usage":{"is_enabled":true,"monthly_limit":1000,"used_credits":200,"utilization":20},
        "future_bucket":{"utilization":100}
    }}))
    .await
    .unwrap();
    assert_eq!(health.windows.len(), 2);
    assert_eq!(health.windows[0].used_percent(), 21);
    assert_eq!(health.windows[1].window_minutes, 10080);
    assert_eq!(health.buckets.len(), 3);
    assert!(health.buckets["seven_day_opus"].exhausted());
    assert_eq!(
        health.buckets["seven_day_sonnet"].remaining_percent(),
        Some(90)
    );
    assert_eq!(
        health.buckets["seven_day_overage_included"].remaining_percent(),
        Some(95)
    );
    assert_eq!(health.ordinary_usage_allowed, Some(true));
    assert!(
        matches!(health.credits_availability,Some(CreditsSummary::Limited { balance }) if balance.as_str()=="800")
    );
}

#[tokio::test]
async fn unavailable_or_changed_usage_never_reports_capacity() {
    for reply in [
        json!({"rate_limits_available":false,"rate_limits":null}),
        json!({"rate_limits_available":true,"rate_limits":null}),
        json!({"rate_limits_available":true,"rate_limits":{"five_hour":{"utilization":"0","resets_at":null}}}),
        json!({"rate_limits_available":true,"rate_limits":{"seven_day":{"utilization":0}}}),
        json!({"rate_limits_available":true,"rate_limits":{"renamed_window":{"utilization":1}}}),
    ] {
        assert!(matches!(
            probe(reply).await,
            Err(ClaudeAdapterError::MalformedUsage { .. })
        ));
    }
}

#[tokio::test]
async fn unanswered_usage_is_cancelled_at_the_injected_deadline() {
    let fixture = Fixture::new();
    let script = program(&fixture.base, "IFS= read -r never");
    let clock = manual_clock();
    let cli = NativeClaudeCli::new(script, clock.clone(), Duration::from_secs(5), vec![]);
    let config = fixture.base.clone();
    let probe =
        tokio::spawn(async move { cli.probe_quota(&config, &ClaudeLaunchAuth::OAuth).await });
    while clock.active_waits().is_empty() {
        assert!(!probe.is_finished());
        tokio::task::yield_now().await;
    }
    clock.advance(Duration::from_secs(5)).unwrap();
    assert!(matches!(
        probe.await.unwrap(),
        Err(ClaudeAdapterError::CliTimedOut)
    ));
}
