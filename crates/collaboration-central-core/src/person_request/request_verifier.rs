//! Central's person-link verifier adapts the shared checked person proof.
use super::refusal::PersonRequestRefusal;
use fleet_runtime_ports::{Clock, Ed25519Verification, Es256Verification, IssuerKeySource};
pub use fleet_signin::person_proof::PersonRequestPolicy;
use fleet_signin::{IssuerSignatureVerifier, person_proof::PersonProofVerifier};
use std::sync::Arc;

pub struct PersonRequestVerifier<Ed, Es, Keys>(PersonProofVerifier<Ed, Es, Keys>);

impl<Ed: Ed25519Verification, Es: Es256Verification, Keys: IssuerKeySource>
    PersonRequestVerifier<Ed, Es, Keys>
{
    #[must_use]
    pub fn new(
        signatures: IssuerSignatureVerifier<Ed, Keys>,
        proofs: Es,
        clock: Arc<dyn Clock>,
        policy: PersonRequestPolicy,
    ) -> Self {
        Self(PersonProofVerifier::new(signatures, proofs, clock, policy))
    }

    pub async fn verify_person_link(
        &self,
        token: &str,
        expected: fleet_signin::person_proof::PersonLinkExpectation<'_>,
    ) -> Result<fleet_signin::person_proof::CheckedPersonLink, PersonRequestRefusal> {
        self.0.verify_person_link(token, expected).await
    }
}
