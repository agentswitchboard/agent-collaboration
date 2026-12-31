//! Bound each response before decoding. Keep interrupted transfers distinct from invalid sizes.
use std::{fmt, marker::PhantomData};

use reqwest::Response;
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, MapAccess, Visitor, value::MapAccessDeserializer},
};
use zeroize::Zeroizing;

pub(crate) const MAX_RESPONSE_BYTES: usize = 64 * 1024;

pub(crate) enum BodyError {
    Interrupted,
    Oversized,
}

pub(crate) async fn read_bounded_body(
    response: &mut Response,
) -> Result<Zeroizing<Vec<u8>>, BodyError> {
    let mut body = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(|_| BodyError::Interrupted)? {
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(BodyError::Oversized);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Decodes one JSON object and nothing after it. A derived struct alone would also accept its
/// fields as a list, in the order they are declared.
pub(crate) fn decode_object<T: DeserializeOwned>(body: &[u8]) -> Result<T, serde_json::Error> {
    struct ObjectVisitor<T>(PhantomData<fn() -> T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a JSON object")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }

    let mut reader = serde_json::Deserializer::from_slice(body);
    let decoded = reader.deserialize_map(ObjectVisitor(PhantomData))?;
    reader.end()?;
    Ok(decoded)
}

/// The `error` code a refusal's JSON body names, or `None` when it names none. Reading it
/// never fails the caller, who already has the status.
pub(crate) async fn read_error_code(response: &mut Response) -> Option<String> {
    #[derive(Deserialize)]
    struct RefusalBody {
        error: String,
    }
    let body = read_bounded_body(response).await.ok()?;
    decode_object(&body).ok().map(|RefusalBody { error }| error)
}
