use crate::{
    custody_backend::{CustodyAccountKey, CustodyStoreId, SecretCustodyBackend},
    data_key::{DataKeyCreation, load_key},
    error::CustodyError,
    sealed_envelope::digest_prefix,
};
use aws_lc_rs::signature::{
    KeyPair, ML_DSA_65, ML_DSA_65_SIGNING, PqdsaKeyPair, UnparsedPublicKey,
};

pub const ML_DSA_65_SEED_BYTES: usize = 32;
pub const ML_DSA_65_PUBLIC_KEY_BYTES: usize = 1952;
pub const ML_DSA_65_SIGNATURE_BYTES: usize = 3309;

pub struct MachineHandoffSigningKey {
    pair: PqdsaKeyPair,
    public_key: Box<[u8; ML_DSA_65_PUBLIC_KEY_BYTES]>,
    kid: String,
}

pub(crate) fn signing_kid(public_key: &[u8; ML_DSA_65_PUBLIC_KEY_BYTES]) -> String {
    format!("mldsa65-sha512-{}", digest_prefix(public_key, 16))
}

pub struct MachineHandoffKeyCustody<'a> {
    backend: &'a dyn SecretCustodyBackend,
    store_id: CustodyStoreId,
}
impl<'a> MachineHandoffKeyCustody<'a> {
    pub fn new(backend: &'a dyn SecretCustodyBackend, store_id: CustodyStoreId) -> Self {
        Self { backend, store_id }
    }
    pub fn load_or_create(&self) -> Result<MachineHandoffSigningKey, CustodyError> {
        MachineHandoffSigningKey::load_or_create(self.backend, self.store_id)
    }
}

impl MachineHandoffSigningKey {
    pub fn load_or_create(
        backend: &dyn SecretCustodyBackend,
        store_id: CustodyStoreId,
    ) -> Result<Self, CustodyError> {
        let seed = load_key(
            backend,
            &CustodyAccountKey::machine_handoff_sign_key(store_id),
            DataKeyCreation::MayCreate,
        )?;
        let pair = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, seed.as_ref())
            .map_err(|_| CustodyError::InvalidKey)?;
        let public_key = Box::new(
            pair.public_key()
                .as_ref()
                .try_into()
                .map_err(|_| CustodyError::Crypto)?,
        );
        let kid = signing_kid(&public_key);
        Ok(Self {
            pair,
            public_key,
            kid,
        })
    }
    pub fn public_key_bytes(&self) -> &[u8; ML_DSA_65_PUBLIC_KEY_BYTES] {
        &self.public_key
    }
    pub fn kid(&self) -> &str {
        &self.kid
    }
    // Pure ML-DSA-65 signs the complete transcript with the empty FIPS 204 context.
    pub(crate) fn sign_challenge(
        &self,
        transcript: &[u8],
    ) -> Result<[u8; ML_DSA_65_SIGNATURE_BYTES], CustodyError> {
        let mut signature = [0; ML_DSA_65_SIGNATURE_BYTES];
        if self
            .pair
            .sign(transcript, &mut signature)
            .map_err(|_| CustodyError::Crypto)?
            != signature.len()
        {
            return Err(CustodyError::Crypto);
        }
        Ok(signature)
    }
}
pub fn verify_ml_dsa_65_signature(
    public_key: &[u8; ML_DSA_65_PUBLIC_KEY_BYTES],
    message: &[u8],
    signature: &[u8; ML_DSA_65_SIGNATURE_BYTES],
) -> Result<(), CustodyError> {
    UnparsedPublicKey::new(&ML_DSA_65, public_key)
        .verify(message, signature)
        .map_err(|_| CustodyError::InvalidSignature)
}
