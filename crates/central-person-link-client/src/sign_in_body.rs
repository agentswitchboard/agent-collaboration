//! Bound each response before decoding. Keep interrupted transfers distinct from invalid sizes.
use reqwest::Response;
use serde::Deserialize;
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

/// The `error` code a refusal's JSON body names, or `None` when it names none. Reading it
/// never fails the caller, who already has the status.
pub(crate) async fn read_error_code(response: &mut Response) -> Option<String> {
    #[derive(Deserialize)]
    struct RefusalBody {
        error: String,
    }
    let body = read_bounded_body(response).await.ok()?;
    serde_json::from_slice(&body)
        .ok()
        .map(|RefusalBody { error }| error)
}
