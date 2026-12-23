use crate::error::CustodyError;
use aws_lc_rs::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    digest::{SHA512, digest},
    hkdf,
    rand::{SecureRandom, SystemRandom},
};
use zeroize::Zeroizing;

pub(crate) fn random_bytes<const N: usize>() -> Result<Zeroizing<[u8; N]>, CustodyError> {
    let mut bytes = Zeroizing::new([0; N]);
    SystemRandom::new()
        .fill(bytes.as_mut())
        .map_err(|_| CustodyError::Crypto)?;
    Ok(bytes)
}

pub(crate) fn digest_prefix(bytes: &[u8], count: usize) -> String {
    digest(&SHA512, bytes)
        .as_ref()
        .iter()
        .take(count)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn encode_lp_fields(
    domain: &[u8],
    version: u8,
    fields: &[&[u8]],
) -> Result<Vec<u8>, CustodyError> {
    let mut bytes = domain.to_vec();
    bytes.push(version);
    for field in fields {
        let len = u32::try_from(field.len()).map_err(|_| CustodyError::InvalidEnvelope)?;
        bytes.extend_from_slice(&len.to_be_bytes());
        bytes.extend_from_slice(field);
    }
    Ok(bytes)
}

pub(crate) fn derive_key(
    secret: &[u8],
    salt: &[u8],
    info: &[u8],
) -> Result<Zeroizing<[u8; 32]>, CustodyError> {
    let mut key = Zeroizing::new([0; 32]);
    hkdf::Salt::new(hkdf::HKDF_SHA512, salt)
        .extract(secret)
        .expand(&[info], &AES_256_GCM)
        .and_then(|okm| okm.fill(key.as_mut()))
        .map_err(|_| CustodyError::Crypto)?;
    Ok(key)
}

fn aes_key(key: &[u8; 32]) -> Result<LessSafeKey, CustodyError> {
    UnboundKey::new(&AES_256_GCM, key)
        .map(LessSafeKey::new)
        .map_err(|_| CustodyError::Crypto)
}

pub(crate) fn encrypt(
    key: &[u8; 32],
    nonce: [u8; 12],
    aad: &[u8],
    secret: &[u8],
) -> Result<Vec<u8>, CustodyError> {
    let mut buffer = Zeroizing::new(Vec::with_capacity(secret.len() + 16));
    buffer.extend_from_slice(secret);
    aes_key(key)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut *buffer,
        )
        .map_err(|_| CustodyError::Crypto)?;
    Ok(std::mem::take(&mut *buffer))
}

pub(crate) fn decrypt(
    key: &[u8; 32],
    nonce: [u8; 12],
    aad: &[u8],
    ciphertext: &[u8],
) -> Result<Zeroizing<Vec<u8>>, CustodyError> {
    let mut bytes = Zeroizing::new(ciphertext.to_vec());
    let len = aes_key(key)?
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut bytes,
        )
        .map_err(|_| CustodyError::InvalidEnvelope)?
        .len();
    bytes.truncate(len);
    Ok(bytes)
}

pub(crate) fn seal(key: &[u8; 32], aad: &[u8], secret: &[u8]) -> Result<Vec<u8>, CustodyError> {
    let nonce = *random_bytes::<12>()?;
    let mut sealed = vec![1];
    sealed.extend_from_slice(&nonce);
    sealed.extend_from_slice(&encrypt(key, nonce, aad, secret)?);
    Ok(sealed)
}

pub(crate) fn open(
    key: &[u8; 32],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, CustodyError> {
    let Some((&1, payload)) = sealed.split_first() else {
        return Err(CustodyError::InvalidEnvelope);
    };
    let (nonce, body) = payload
        .split_first_chunk::<12>()
        .ok_or(CustodyError::InvalidEnvelope)?;
    decrypt(key, *nonce, aad, body)
}
