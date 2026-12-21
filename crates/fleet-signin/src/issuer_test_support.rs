//! Real issuer signatures for the Central profile tests.
use aws_lc_rs::signature::{ML_DSA_65, PqdsaKeyPair, UnparsedPublicKey};
use fleet_runtime_ports::{
    ML_DSA_65_SIGNATURE_BYTES, MlDsa65PublicKey, MlDsa65Signature, MlDsa65Verification,
    SignatureValidity, VerifyFailure,
};

#[derive(Clone)]
pub(crate) struct TestIssuerCrypto;

impl MlDsa65Verification for TestIssuerCrypto {
    async fn verify_ml_dsa_65(
        &self,
        key: &MlDsa65PublicKey,
        signed: &[u8],
        signature: &MlDsa65Signature,
    ) -> Result<SignatureValidity, VerifyFailure> {
        Ok(
            if UnparsedPublicKey::new(&ML_DSA_65, key)
                .verify(signed, signature)
                .is_ok()
            {
                SignatureValidity::Valid
            } else {
                SignatureValidity::Invalid
            },
        )
    }
}

pub(crate) fn issuer_signature(key: &PqdsaKeyPair, signed: &str) -> Vec<u8> {
    let mut signature = vec![0; ML_DSA_65_SIGNATURE_BYTES];
    assert_eq!(
        key.sign(signed.as_bytes(), &mut signature).unwrap(),
        signature.len()
    );
    signature
}
