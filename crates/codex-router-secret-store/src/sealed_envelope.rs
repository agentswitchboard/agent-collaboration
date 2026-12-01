//! The one sealed-row envelope shared by the typed sealers: a format version
//! byte, the AES-GCM nonce, then the ciphertext. Each sealer's context types
//! build its associated data; no caller passes raw associated data in.

use zeroize::Zeroizing;

use crate::{
    credential_cipher::{self, AES_GCM_NONCE_LENGTH, AES_GCM_TAG_LENGTH},
    data_key_custody::PooledCredentialDataKey,
    model::SecretStoreError,
};

const HEADER_LENGTH: usize = 1 + AES_GCM_NONCE_LENGTH;

/// Associated data: the domain, the format version byte, then each field as a
/// big-endian `u32` length and its bytes.
pub(crate) fn associated_data(
    domain: &[u8],
    version: u8,
    fields: &[&str],
) -> Result<Vec<u8>, SecretStoreError> {
    let mut encoded = domain.to_vec();
    encoded.push(version);
    for field in fields {
        let length =
            u32::try_from(field.len()).map_err(|_| SecretStoreError::InvalidCredentialEnvelope)?;
        encoded.extend_from_slice(&length.to_be_bytes());
        encoded.extend_from_slice(field.as_bytes());
    }
    Ok(encoded)
}

/// Seals `plaintext` under a fresh random nonce.
pub(crate) fn seal(
    key: &PooledCredentialDataKey,
    version: u8,
    associated_data: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, SecretStoreError> {
    let (nonce, ciphertext) = credential_cipher::encrypt(key, associated_data, plaintext)?;
    Ok(encode(version, &nonce, &ciphertext))
}

/// Authenticates `sealed` against its associated data and opens it.
pub(crate) fn open(
    key: &PooledCredentialDataKey,
    version: u8,
    associated_data: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, SecretStoreError> {
    let (&stored_version, payload) = sealed
        .split_first()
        .ok_or(SecretStoreError::InvalidCredentialEnvelope)?;
    let (nonce, ciphertext) = payload
        .split_at_checked(AES_GCM_NONCE_LENGTH)
        .ok_or(SecretStoreError::InvalidCredentialEnvelope)?;
    if stored_version != version || ciphertext.len() <= AES_GCM_TAG_LENGTH {
        return Err(SecretStoreError::InvalidCredentialEnvelope);
    }
    let nonce = nonce
        .try_into()
        .map_err(|_| SecretStoreError::InvalidCredentialEnvelope)?;
    Ok(Zeroizing::new(credential_cipher::decrypt(
        key,
        associated_data,
        nonce,
        ciphertext,
    )?))
}

pub(crate) fn encode(
    version: u8,
    nonce: &[u8; AES_GCM_NONCE_LENGTH],
    ciphertext: &[u8],
) -> Vec<u8> {
    let mut sealed = Vec::with_capacity(HEADER_LENGTH + ciphertext.len());
    sealed.push(version);
    sealed.extend_from_slice(nonce);
    sealed.extend_from_slice(ciphertext);
    sealed
}
