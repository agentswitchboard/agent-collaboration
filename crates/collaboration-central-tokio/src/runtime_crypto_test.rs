use super::NativeMlDsa65;
use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use fleet_runtime_ports::{MlDsa65Verification, SignatureValidity};

#[tokio::test]
async fn ml_dsa_65_rejects_a_changed_message_and_an_unpublished_signer() {
    // Arrange: fixed public test fixture seeds, never deployment keys.
    let signer = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[7; 32]).unwrap();
    let other_signer = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[8; 32]).unwrap();
    let message = b"signed organization statement";
    let mut signature = vec![0; fleet_runtime_ports::ML_DSA_65_SIGNATURE_BYTES];
    signer.sign(message, &mut signature).unwrap();
    let signature: &fleet_runtime_ports::MlDsa65Signature =
        signature.as_slice().try_into().unwrap();
    let key = signer.public_key().as_ref().try_into().unwrap();
    let other_key = other_signer.public_key().as_ref().try_into().unwrap();

    // Act / Assert: these outcomes fail if the adapter ignores signatures.
    assert_eq!(
        NativeMlDsa65
            .verify_ml_dsa_65(key, message, signature)
            .await,
        Ok(SignatureValidity::Valid)
    );
    assert_eq!(
        NativeMlDsa65
            .verify_ml_dsa_65(key, b"changed", signature)
            .await,
        Ok(SignatureValidity::Invalid)
    );
    assert_eq!(
        NativeMlDsa65
            .verify_ml_dsa_65(other_key, message, signature)
            .await,
        Ok(SignatureValidity::Invalid)
    );
}
