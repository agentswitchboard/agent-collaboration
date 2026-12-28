//! ACP cost is a JSON number. Keep its spelling before the SDK turns it into a float.
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use switchboard_session_payloads::{
    MoneyAmount, MoneyCurrency, SessionBody, UsageAmount, UsageMetric, UsageReading, UsageScope,
};

const RAW_USAGE: &str = "_routerRawUsage";

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(borrow)]
    params: Params<'a>,
}

#[derive(Deserialize)]
struct Params<'a> {
    #[serde(borrow)]
    update: &'a RawValue,
}

fn preserve_one(frame: &str, value: &mut Value) -> bool {
    if value.get("method").and_then(Value::as_str) != Some("session/update")
        || value
            .pointer("/params/update/sessionUpdate")
            .and_then(Value::as_str)
            != Some("usage_update")
    {
        return false;
    }
    let Some(params) = value.get_mut("params").and_then(Value::as_object_mut) else {
        return false;
    };
    // Never trust a peer-supplied copy. This field travels only to the local projection.
    let removed = params.remove(RAW_USAGE).is_some();
    if params
        .get("update")
        .and_then(|update| update.get("cost"))
        .is_none()
    {
        return removed;
    }
    let Ok(raw) = serde_json::from_str::<Envelope<'_>>(frame) else {
        return removed;
    };
    params.insert(
        RAW_USAGE.into(),
        Value::String(raw.params.update.get().into()),
    );
    true
}

pub(crate) fn preserve_cost(frame: &str, value: &mut Value) -> bool {
    let Some(batch) = value.as_array_mut() else {
        return preserve_one(frame, value);
    };
    if !batch.iter().any(|v| {
        v.pointer("/params/update/sessionUpdate")
            .and_then(Value::as_str)
            == Some("usage_update")
    }) {
        return false;
    }
    let Ok(entries) = serde_json::from_str::<Vec<&RawValue>>(frame) else {
        return false;
    };
    let mut changed = false;
    for (entry, raw) in batch.iter_mut().zip(entries) {
        changed |= preserve_one(raw.get(), entry);
    }
    changed
}

pub(crate) fn usage_text(params: &Value) -> String {
    if let Some(raw) = params.get(RAW_USAGE).and_then(Value::as_str) {
        return raw.to_owned();
    }
    params["update"].to_string()
}

#[derive(Deserialize)]
struct Reading<'a> {
    used: u64,
    size: u64,
    #[serde(borrow)]
    cost: Option<Price<'a>>,
}

#[derive(Deserialize)]
struct Price<'a> {
    #[serde(borrow)]
    amount: &'a RawValue,
    currency: MoneyCurrency,
}

#[derive(PartialEq)]
pub(crate) enum ReportedUsage {
    Readings(Vec<UsageReading>),
    Unreadable(String),
}

impl ReportedUsage {
    pub(crate) fn parse(text: &str) -> Self {
        match readings(text) {
            Some(values) => Self::Readings(values),
            None => Self::Unreadable(text.to_owned()),
        }
    }

    pub(crate) fn bodies(&self) -> Vec<SessionBody> {
        match self {
            Self::Readings(values) => values
                .iter()
                .cloned()
                .map(|reading| SessionBody::Usage { reading })
                .collect(),
            Self::Unreadable(text) => vec![SessionBody::Other {
                source_kind: "usage".into(),
                text: Some(text.clone()),
            }],
        }
    }
}

fn readings(text: &str) -> Option<Vec<UsageReading>> {
    let reading = serde_json::from_str::<Reading<'_>>(text).ok()?;
    let mut readings = vec![UsageReading {
        metric: UsageMetric::ContextUsed,
        scope: UsageScope::Session,
        amount: UsageAmount::Count {
            value: reading.used.into(),
            capacity: Some(reading.size.into()),
        },
    }];
    if let Some(cost) = reading.cost {
        readings.push(UsageReading {
            metric: UsageMetric::Cost,
            scope: UsageScope::Session,
            amount: UsageAmount::Money {
                amount: decimal(cost.amount.get())?,
                currency: cost.currency,
            },
        });
    }
    Some(readings)
}

// MoneyAmount accepts decimal digits only. Expand JSON exponents by moving
// the point, retaining fractional zeros and bounding allocation before padding.
fn decimal(raw: &str) -> Option<MoneyAmount> {
    if !raw.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let Some((base, exponent)) = raw.split_once(['e', 'E']) else {
        return raw.parse().ok();
    };
    let (whole, fraction) = base.split_once('.').unwrap_or((base, ""));
    let point = i64::try_from(whole.len())
        .ok()?
        .checked_add(exponent.parse::<i64>().ok()?)?;
    if !(-40..=40).contains(&point) || base.len() > 81 {
        return None;
    }
    let digits = format!("{whole}{fraction}");
    let split = usize::try_from(point.max(0)).ok()?;
    let value = if point <= 0 {
        format!("0.{}{}", "0".repeat(usize::try_from(-point).ok()?), digits)
    } else if split >= digits.len() {
        format!("{}{}", digits, "0".repeat(split - digits.len()))
    } else {
        let (integer, fraction) = digits.split_at_checked(split)?;
        format!("{integer}.{fraction}")
    };
    let trimmed = value.trim_start_matches('0');
    if trimmed.is_empty() || trimmed.starts_with('.') {
        format!("0{trimmed}").parse().ok()
    } else {
        trimmed.parse().ok()
    }
}
