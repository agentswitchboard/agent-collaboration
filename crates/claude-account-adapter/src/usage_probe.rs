//! Only control requests cross this pipe. No session prompt is constructed.
use crate::{
    ClaudeAdapterError as Error, ClaudeLaunchAuth, claude_model_limit_id, parse_claude_usage_json,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Mutex};
use switchboard_account_contracts::{CreditBalance, CreditsSummary, ProfileQuotaHealth};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

// Bound stdout buffering to 1 MiB per probe, including an unterminated line (D204).
const RESPONSE_LIMIT: u64 = 1024 * 1024;
// Each request id belongs to a single process-local control stream.
const INITIALIZE: &str = "initialize";
const USAGE: &str = "usage";

fn malformed() -> Error {
    Error::MalformedUsage {
        reason: "unexpected Claude get_usage response",
    }
}

pub(crate) async fn read_usage(
    child: &mut tokio::process::Child,
    auth: &ClaudeLaunchAuth,
    now: i64,
) -> Result<ProfileQuotaHealth, Error> {
    let mut input = child.stdin.take().ok_or(Error::CliUnavailable)?;
    let mut output = BufReader::new(
        child
            .stdout
            .take()
            .ok_or(Error::CliUnavailable)?
            .take(RESPONSE_LIMIT),
    )
    .lines();
    for (id, request) in [
        (INITIALIZE, json!({"subtype":"initialize"})),
        (USAGE, json!({"subtype":"get_usage","skip_behaviors":true})),
    ] {
        let message = json!({"type":"control_request", "request_id":id, "request":request});
        input.write_all(format!("{message}\n").as_bytes()).await?;
        input.flush().await?;
        loop {
            let line = output.next_line().await?.ok_or_else(malformed)?;
            let frame: Value = serde_json::from_str(&line).map_err(|_| malformed())?;
            if frame.get("type").and_then(Value::as_str) != Some("control_response") {
                continue;
            }
            let response = frame.get("response").ok_or_else(malformed)?;
            if response.get("request_id").and_then(Value::as_str) != Some(id)
                || response.get("subtype").and_then(Value::as_str) != Some("success")
            {
                return Err(malformed());
            }
            if id == USAGE {
                return decode_limits(response.get("response").ok_or_else(malformed)?, auth, now);
            }
            break;
        }
    }
    Err(malformed())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExtraUsage {
    is_enabled: bool,
    monthly_limit: Option<f64>,
    used_credits: Option<f64>,
    utilization: Option<f64>,
    currency: Option<String>,
}

impl ExtraUsage {
    fn credits(self) -> Result<CreditsSummary, Error> {
        if !self.is_enabled {
            return Ok(CreditsSummary::None);
        }
        if self.currency.as_deref().is_some_and(str::is_empty)
            || self.utilization.is_some_and(|value| value < 0.0)
        {
            return Err(malformed());
        }
        let (Some(limit), Some(used)) = (self.monthly_limit, self.used_credits) else {
            return Ok(CreditsSummary::None);
        };
        if limit < 0.0 || used < 0.0 {
            return Err(malformed());
        }
        let balance =
            CreditBalance::new((limit - used).max(0.0).to_string()).map_err(|_| malformed())?;
        Ok(CreditsSummary::Limited { balance })
    }
}

fn safe_limit_name(name: &str) -> &str {
    if name.is_empty()
        || name.len() > 64
        || name.starts_with("sk-")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return "redacted";
    }
    name
}

fn unknown_limit(name: &str) {
    static SEEN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let limit_name = safe_limit_name(name);
    let first = {
        let mut names = SEEN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        names.len() < 64 && names.insert(limit_name.to_owned())
    };
    if first {
        tracing::warn!(
            limit_name = limit_name,
            "Claude reported an unrecognized rate limit"
        );
    }
}

fn add_window(
    windows: &mut serde_json::Map<String, Value>,
    name: &str,
    raw: &Value,
) -> Result<(), Error> {
    let mut window = raw.as_object().cloned().ok_or_else(malformed)?;
    if !window.contains_key("resets_at") || !window.get("utilization").is_some_and(Value::is_number)
    {
        return Err(malformed());
    }
    if window
        .remove("utilization_precise")
        .is_some_and(|v| !v.is_null() && !v.is_number())
    {
        return Err(malformed());
    }
    window.remove("display_name");
    if windows
        .insert(name.to_owned(), Value::Object(window))
        .is_some()
    {
        return Err(malformed());
    }
    Ok(())
}

fn decode_limits(
    response: &Value,
    auth: &ClaudeLaunchAuth,
    now: i64,
) -> Result<ProfileQuotaHealth, Error> {
    match response
        .get("rate_limits_available")
        .and_then(Value::as_bool)
    {
        Some(true) => {}
        Some(false)
            if !matches!(auth, ClaudeLaunchAuth::OAuth)
                && response.get("rate_limits").is_some_and(Value::is_null) =>
        {
            return Err(Error::LimitsNotApplicable);
        }
        _ => return Err(malformed()),
    }
    let limits = response
        .get("rate_limits")
        .and_then(Value::as_object)
        .ok_or_else(malformed)?;
    let mut windows = serde_json::Map::new();
    let mut credits = CreditsSummary::None;
    for (name, raw) in limits {
        match name.as_str() {
            "five_hour"
            | "seven_day"
            | "seven_day_opus"
            | "seven_day_sonnet"
            | "seven_day_overage_included" => {
                if !raw.is_null() {
                    add_window(&mut windows, name, raw)?;
                }
            }
            "model_scoped" => {
                for row in raw.as_array().ok_or_else(malformed)? {
                    let display = row
                        .get("display_name")
                        .and_then(Value::as_str)
                        .ok_or_else(malformed)?;
                    if let Some(id) = claude_model_limit_id(display) {
                        add_window(&mut windows, id, row)?;
                    } else {
                        unknown_limit(display);
                    }
                }
            }
            "extra_usage" if raw.is_null() => {}
            "extra_usage" => {
                let extra: ExtraUsage =
                    serde_json::from_value(raw.clone()).map_err(|_| malformed())?;
                credits = extra.credits()?;
            }
            _ => unknown_limit(name),
        }
    }
    if !windows.contains_key("five_hour") && !windows.contains_key("seven_day") {
        return Err(malformed());
    }
    let mut health =
        parse_claude_usage_json(&serde_json::to_vec(&windows).map_err(|_| malformed())?, now)?;
    health.credits_availability = Some(credits);
    Ok(health)
}
