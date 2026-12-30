//! The owning check of every Router-owned contract the edge checker selects (D0 R52; correction 3,
//! item B): one registry that every part test and the live recording checker use, so a frame is
//! held to the same owning code wherever it is checked.
//!
//! The shared session profile codecs check the Router-owned ACP methods and metadata.

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use session_event_model::session_profile_codec::{
    InitializeProfileMetadata, QueueAddRequest, QueueAddResult, QueueCancelRequest,
    QueueCancelResult, QueueListRequest, QueueListResult, SessionResponseProfileMetadata,
    StateNotification, SteeringOutcome, SteeringRequest,
};

/// A codec that decodes a raw value with the owning type and encodes it again.
pub type RoundTrip = fn(&Value) -> Result<Value, String>;

/// The owning Zod schema's verdict and the Rust decoder's outcome on one raw value, `(zod, rust)`.
pub type Verdicts = fn(&Value) -> Result<(Value, Value), String>;

/// Every round-trip and decode-only owning check, by contract name.
#[must_use]
pub fn round_trips() -> Vec<(&'static str, RoundTrip)> {
    vec![
        ("steeringParams", round_trip::<SteeringRequest>),
        ("steeringResult", round_trip::<SteeringOutcome>),
        ("queueAddParams", round_trip::<QueueAddRequest>),
        ("queueAddResult", round_trip::<QueueAddResult>),
        ("queueListParams", round_trip::<QueueListRequest>),
        ("queueListResult", round_trip::<QueueListResult>),
        ("queueCancelParams", round_trip::<QueueCancelRequest>),
        ("queueCancelResult", round_trip::<QueueCancelResult>),
        ("stateParams", round_trip::<StateNotification>),
        ("initializeMeta", round_trip::<InitializeProfileMetadata>),
        (
            "sessionResultMeta",
            round_trip::<SessionResponseProfileMetadata>,
        ),
    ]
}

/// Every verdict owning check, by contract name.
#[must_use]
pub fn verdicts() -> Vec<(&'static str, Verdicts)> {
    Vec::new()
}

/// Decodes `raw` with the owning type `T` and encodes it again.
fn round_trip<T: Serialize + DeserializeOwned>(raw: &Value) -> Result<Value, String> {
    let decoded: T = serde_json::from_value(raw.clone()).map_err(|error| error.to_string())?;
    serde_json::to_value(decoded).map_err(|error| error.to_string())
}
