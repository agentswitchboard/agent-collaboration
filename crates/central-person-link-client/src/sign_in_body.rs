//! Bound each response before decoding. Keep interrupted transfers distinct from invalid sizes.
use reqwest::Response;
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
