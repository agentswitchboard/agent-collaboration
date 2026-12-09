//! ML-DSA-65 (FIPS 204) signature verification on aws-lc-rs, the library Central signs with.
//! Verification is offline: the public key comes from the authenticated feed, never a fetch.

use aws_lc_rs::signature::{ML_DSA_65, UnparsedPublicKey};
use fleet_runtime_ports::{
    MlDsa65PublicKey, MlDsa65Signature, MlDsa65Verification, SignatureValidity, VerifyFailure,
};

/// The Mac's ML-DSA-65 verification port.
#[derive(Clone, Copy, Debug, Default)]
pub struct MacMlDsa65Verifier;

impl MlDsa65Verification for MacMlDsa65Verifier {
    async fn verify_ml_dsa_65(
        &self,
        public_key: &MlDsa65PublicKey,
        message: &[u8],
        signature: &MlDsa65Signature,
    ) -> Result<SignatureValidity, VerifyFailure> {
        let valid = UnparsedPublicKey::new(&ML_DSA_65, public_key)
            .verify(message, signature)
            .is_ok();
        Ok(if valid {
            SignatureValidity::Valid
        } else {
            SignatureValidity::Invalid
        })
    }
}
