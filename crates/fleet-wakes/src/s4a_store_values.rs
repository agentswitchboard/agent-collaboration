//! The value codecs every S4a row shares. A stored value is corrupt, never coerced, when it is
//! unknown, out of range or in a non-canonical text.
use central_engine_model::{EngineTime, supported_time};
use central_storage::StoreFailure;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use serde::{Serialize, de::DeserializeOwned};

/// A stored time is valid only in Central's supported range and in the one canonical
/// text it was written in.
pub(crate) fn time(stored: &str, column: &str) -> Result<EngineTime, StoreFailure> {
    let parsed: EngineTime = stored.parse().map_err(|_| corrupt(column))?;
    if !supported_time(parsed) || format_utc_millis(parsed) != stored {
        return Err(corrupt(column));
    }
    Ok(parsed)
}

pub(crate) fn required<'value>(
    value: Option<&'value str>,
    column: &str,
) -> Result<&'value str, StoreFailure> {
    value.ok_or_else(|| corrupt(column))
}

pub(crate) fn encode_json(value: &impl Serialize, column: &str) -> Result<String, StoreFailure> {
    serde_json::to_string(value).map_err(|_| corrupt(column))
}

pub(crate) fn decode_json<Value: DeserializeOwned>(
    stored: &str,
    column: &str,
) -> Result<Value, StoreFailure> {
    serde_json::from_str(stored).map_err(|_| corrupt(column))
}

/// A value whose JSON form is one string, stored as that string alone.
pub(crate) fn token(value: &impl Serialize, column: &str) -> Result<String, StoreFailure> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(word)) => Ok(word),
        Ok(_) | Err(_) => Err(corrupt(column)),
    }
}

pub(crate) fn from_token<Value: DeserializeOwned>(
    stored: &str,
    column: &str,
) -> Result<Value, StoreFailure> {
    serde_json::from_value(serde_json::Value::String(stored.to_owned()))
        .map_err(|_| corrupt(column))
}
